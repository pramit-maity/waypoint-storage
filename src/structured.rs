//! Live Boa values, backed by the storage graph. Install on a fresh realm.
use crate::{
    Engine, MIB, STANDARD,
    graph::{Graph, Node},
};
use boa_engine::{
    Context, JsBigInt, JsError, JsNativeError, JsObject, JsResult, JsString, JsValue,
    NativeFunction, js_string,
    object::builtins::*,
    property::{PropertyDescriptor, PropertyKey},
};
use std::collections::HashMap;
pub mod async_store;
pub mod idb;
mod pixels;
mod platform;
mod ports;
const CAP: usize = 100_000;
fn fail(c: &mut Context) -> JsError {
    if let Ok(o) = platform::error(c) {
        return JsError::from_opaque(o.into());
    }
    JsNativeError::typ().with_message("DataCloneError").into()
}
fn js(s: &[u16]) -> JsString {
    JsString::from(s)
}
#[derive(Default)]
struct Writer {
    seen: HashMap<JsObject, usize>,
    nodes: Vec<Node>,
    cost: usize,
}
impl Writer {
    fn visit(&mut self, v: &JsValue, c: &mut Context, d: usize) -> JsResult<usize> {
        if let Some(o) = v.as_object()
            && let Some(i) = self.seen.get(&o)
        {
            return Ok(*i);
        }
        if self.nodes.len() >= CAP || d > 192 {
            return Err(fail(c));
        }
        let i = self.nodes.len();
        self.nodes.push(Node::Undefined);
        let n = if v.is_undefined() {
            Node::Undefined
        } else if v.is_null() {
            Node::Null
        } else if let Some(b) = v.as_boolean() {
            Node::Bool(b)
        } else if let Some(x) = v.as_number() {
            Node::FloatBits(x.to_bits())
        } else if let Some(x) = v.as_bigint() {
            Node::BigInt(x.to_string_radix(10))
        } else if let Some(x) = v.as_string() {
            Node::Utf16(x.iter().collect())
        } else if let Some(o) = v.as_object() {
            self.seen.insert(o.clone(), i);
            self.object(o, c, d + 1)?
        } else {
            return Err(fail(c));
        };
        self.cost += serde_json::to_vec(&n).map_err(|_| fail(c))?.len();
        if self.cost > 32 * MIB {
            return Err(fail(c));
        }
        self.nodes[i] = n;
        Ok(i)
    }
    fn object(&mut self, o: JsObject, c: &mut Context, d: usize) -> JsResult<Node> {
        if o.is_callable() {
            return Err(fail(c));
        }
        if let Ok(b) = JsArrayBuffer::from_object(o.clone()) {
            let data = b.data().ok_or_else(|| fail(c))?;
            if data.len() > 24 * MIB {
                return Err(fail(c));
            }
            let base64 = STANDARD.encode(&*data);
            drop(data);
            return Ok(match platform::maximum(&o, c)? {
                Some(max) => Node::Resizable { base64, max },
                None => Node::ArrayBuffer(base64),
            });
        }
        if let Ok(t) = JsTypedArray::from_object(o.clone()) {
            let kind = format!("{:?}Array", t.kind().ok_or_else(|| fail(c))?);
            return Ok(Node::TypedArray {
                kind,
                buffer: self.visit(&t.buffer(c)?, c, d)?,
                offset: t.byte_offset(c)?,
                length: t.length(c)?,
            });
        }
        if let Ok(t) = JsDataView::from_object(o.clone()) {
            return Ok(Node::TypedArray {
                kind: "DataView".into(),
                buffer: self.visit(&t.buffer(c)?, c, d)?,
                offset: t.byte_offset(c)? as usize,
                length: t.byte_length(c)? as usize,
            });
        }
        if let Ok(m) = JsMap::from_object(o.clone()) {
            let mut raw = vec![];
            m.for_each_native(|k, v| {
                raw.push((k, v));
                Ok(())
            })?;
            let mut out = vec![];
            for (k, v) in raw {
                out.push((self.visit(&k, c, d)?, self.visit(&v, c, d)?))
            }
            return Ok(Node::Map(out));
        }
        if let Ok(s) = JsSet::from_object(o.clone()) {
            let mut raw = vec![];
            s.for_each_native(|v| {
                raw.push(v);
                Ok(())
            })?;
            let mut out = vec![];
            for v in raw {
                out.push(self.visit(&v, c, d)?)
            }
            return Ok(Node::Set(out));
        }
        if let Ok(x) = JsDate::from_object(o.clone()) {
            let ms = x.get_time(c)?.as_number().ok_or_else(|| fail(c))?;
            return Ok(if ms.is_nan() {
                Node::InvalidDate
            } else {
                Node::Date(ms as i64)
            });
        }
        if let Ok(x) = JsRegExp::from_object(o.clone()) {
            return Ok(Node::Regexp {
                source: x.source(c)?,
                flags: x.flags(c)?,
            });
        }
        if let Some(n) = pixels::encode(&o, self, c, d)? {
            return Ok(n);
        }
        if let Some(n) = platform::encode(&o) {
            return Ok(n);
        }
        if o.is::<boa_engine::builtins::error::Error>() {
            let name = o
                .get(js_string!("name"), c)?
                .as_string()
                .map(|s| s.to_std_string_escaped())
                .unwrap_or_default();
            let own = |k: &str| {
                o.borrow()
                    .properties()
                    .get(&PropertyKey::from(JsString::from(k)))
                    .and_then(|d| d.value().cloned())
            };
            let message = own("message")
                .map(|m| m.to_string(c).map(|s| s.iter().collect()))
                .transpose()?;
            let cause = own("cause").map(|v| self.visit(&v, c, d)).transpose()?;
            return Ok(Node::Exception {
                name,
                message,
                cause,
            });
        }
        macro_rules! boxed {
            ($ty:ty) => {
                if let Some(n) = o.downcast_ref::<$ty>() {
                    let v: JsValue = (*n).clone().into();
                    drop(n);
                    return Ok(Node::Boxed(self.visit(&v, c, d)?));
                }
            };
        }
        boxed!(bool);
        boxed!(f64);
        boxed!(JsString);
        boxed!(JsBigInt);
        if !o.is_ordinary() && !o.is_array() {
            return Err(fail(c));
        }
        let length = if o.is_array() {
            Some(JsArray::from_object(o.clone())?.length(c)? as u32)
        } else {
            None
        };
        let mut fields = vec![];
        for key in o.own_property_keys(c)? {
            let text = match &key {
                PropertyKey::Symbol(_) => continue,
                PropertyKey::String(s) => s.clone(),
                PropertyKey::Index(n) => JsString::from(n.get().to_string()),
            };
            if !o
                .borrow()
                .properties()
                .get(&key)
                .is_some_and(|p| p.enumerable() == Some(true))
            {
                continue;
            }
            let item = o.get(key, c)?;
            fields.push((text.iter().collect(), self.visit(&item, c, d)?));
        }
        Ok(if let Some(length) = length {
            Node::Sparse { length, fields }
        } else {
            Node::Plain(fields)
        })
    }
}
pub fn serialize(v: &JsValue, c: &mut Context) -> JsResult<Graph> {
    let mut w = Writer::default();
    let root = w.visit(v, c, 0)?;
    Ok(Graph {
        root,
        nodes: w.nodes,
    })
}
fn buffer(text: &str, c: &mut Context) -> JsResult<JsArrayBuffer> {
    let bytes = STANDARD.decode(text).map_err(|_| fail(c))?;
    let b = JsArrayBuffer::new(bytes.len(), c)?;
    b.data_mut().ok_or_else(|| fail(c))?.copy_from_slice(&bytes);
    Ok(b)
}
fn view(kind: &str, b: JsValue, off: usize, len: usize, c: &mut Context) -> JsResult<JsValue> {
    let ct = c.intrinsics().constructors();
    let ctor = match kind {
        "Int8Array" => ct.typed_int8_array(),
        "Uint8Array" => ct.typed_uint8_array(),
        "Uint8ClampedArray" => ct.typed_uint8clamped_array(),
        "Int16Array" => ct.typed_int16_array(),
        "Uint16Array" => ct.typed_uint16_array(),
        "Int32Array" => ct.typed_int32_array(),
        "Uint32Array" => ct.typed_uint32_array(),
        "BigInt64Array" => ct.typed_bigint64_array(),
        "BigUint64Array" => ct.typed_biguint64_array(),
        "Float16Array" => ct.typed_float16_array(),
        "Float32Array" => ct.typed_float32_array(),
        "Float64Array" => ct.typed_float64_array(),
        "DataView" => ct.data_view(),
        _ => return Err(fail(c)),
    }
    .constructor();
    Ok(ctor
        .construct(&[b, off.into(), len.into()], None, c)?
        .into())
}
/// Allocate, resolve buffer views, then link. This preserves graph identity.
pub fn deserialize(g: &Graph, c: &mut Context) -> JsResult<JsValue> {
    decode(g, &[], c)
}
fn decode(g: &Graph, moved: &[JsValue], c: &mut Context) -> JsResult<JsValue> {
    g.validate().map_err(|_| fail(c))?;
    let mut v = Vec::with_capacity(g.nodes.len());
    for n in &g.nodes {
        use Node::*;
        let value: JsValue = match n {
            Undefined => JsValue::undefined(),
            Null => JsValue::null(),
            Bool(b) => (*b).into(),
            Number(x) => (*x).into(),
            FloatBits(n) => f64::from_bits(*n).into(),
            String(s) => JsString::from(s.as_str()).into(),
            Utf16(s) => js(s).into(),
            BigInt(s) => JsBigInt::from_string(s).ok_or_else(|| fail(c))?.into(),
            Plain(_) | Object(_) => JsObject::with_object_proto(c.intrinsics()).into(),
            Sparse { length, .. } => {
                let a = JsArray::new(c)?;
                a.set(js_string!("length"), *length, true, c)?;
                a.into()
            }
            Array(_) => JsArray::new(c)?.into(),
            Map(_) => JsMap::new(c).into(),
            Set(_) => JsSet::new(c).into(),
            ArrayBuffer(s) => buffer(s, c)?.into(),
            Resizable { base64, max } => buffer(base64, c)?.with_max_byte_length(*max).into(),
            Regexp { source, flags } => JsRegExp::new(
                JsString::from(source.as_str()),
                JsString::from(flags.as_str()),
                c,
            )?
            .into(),
            InvalidDate | Date(_) => {
                let t = if let Date(ms) = n {
                    *ms as f64
                } else {
                    f64::NAN
                };
                c.intrinsics()
                    .constructors()
                    .date()
                    .constructor()
                    .construct(&[t.into()], None, c)?
                    .into()
            }
            Exception { name, message, .. } => {
                let ct = c.intrinsics().constructors();
                let ctor = match name.as_str() {
                    "TypeError" => ct.type_error(),
                    "RangeError" => ct.range_error(),
                    "URIError" => ct.uri_error(),
                    "SyntaxError" => ct.syntax_error(),
                    "ReferenceError" => ct.reference_error(),
                    "EvalError" => ct.eval_error(),
                    _ => ct.error(),
                }
                .constructor();
                let msg = message
                    .as_ref()
                    .map_or_else(JsValue::undefined, |s| js(s).into());
                ctor.construct(&[msg], None, c)?.into()
            }
            Geometry { rect, values } => pixels::geometry(*rect, *values, c)?,
            Pixels { .. } | Boxed(_) | TypedArray { .. } => JsValue::undefined(),
            Blob { .. } | File { .. } | DomException { .. } => platform::decode(n, c)?,
        };
        v.push(moved.get(v.len()).cloned().unwrap_or(value));
    }
    for (i, n) in g.nodes.iter().enumerate() {
        match n {
            Node::Boxed(j) => v[i] = v[*j].to_object(c)?.into(),
            Node::TypedArray {
                buffer,
                offset,
                length,
                kind,
            } => v[i] = view(kind, v[*buffer].clone(), *offset, *length, c)?,
            _ => (),
        }
    }
    for (i, n) in g.nodes.iter().enumerate() {
        if let Node::Pixels {
            width,
            height,
            space,
            data,
        } = n
        {
            v[i] = pixels::image(*width, *height, space, v[*data].clone(), c)?
        }
    }
    for (i, n) in g.nodes.iter().enumerate() {
        let Some(o) = v[i].as_object() else { continue };
        match n {
            Node::Plain(p) | Node::Sparse { fields: p, .. } => {
                for (k, j) in p {
                    o.create_data_property_or_throw(js(k), v[*j].clone(), c)?;
                }
            }
            Node::Object(p) => {
                for (k, j) in p {
                    o.create_data_property_or_throw(JsString::from(k.as_str()), v[*j].clone(), c)?;
                }
            }
            Node::Array(a) => {
                for (index, j) in a.iter().enumerate() {
                    o.create_data_property_or_throw(index, v[*j].clone(), c)?;
                }
            }
            Node::Set(a) => {
                let s = JsSet::from_object(o).map_err(|_| fail(c))?;
                for j in a {
                    s.add(v[*j].clone(), c)?;
                }
            }
            Node::Map(a) => {
                let m = JsMap::from_object(o)?;
                for (k, j) in a {
                    m.set(v[*k].clone(), v[*j].clone(), c)?;
                }
            }
            Node::Exception { cause: Some(j), .. } => {
                o.define_property_or_throw(
                    js_string!("cause"),
                    PropertyDescriptor::builder()
                        .value(v[*j].clone())
                        .enumerable(false)
                        .writable(true)
                        .configurable(true),
                    c,
                )?;
            }
            _ => (),
        }
    }
    Ok(v[g.root].clone())
}
pub fn clone_value(v: &JsValue, transfer: &[JsObject], c: &mut Context) -> JsResult<JsValue> {
    Ok(ports::transfer(v, transfer, c)?.0)
}
pub fn install(c: &mut Context) -> JsResult<()> {
    platform::install(c)?;
    ports::install(c)?;
    pixels::install(c)?;
    c.register_global_builtin_callable(
        js_string!("structuredClone"),
        1,
        NativeFunction::from_fn_ptr(|_, args, c| {
            let v = args
                .first()
                .ok_or_else(|| JsNativeError::typ().with_message("missing value"))?;
            let mut list = vec![];
            if let Some(opt) = args.get(1).filter(|o| !o.is_null_or_undefined()) {
                let opts = opt
                    .as_object()
                    .ok_or_else(|| JsNativeError::typ().with_message("expected options"))?;
                let t = opts.get(js_string!("transfer"), c)?;
                if !t.is_undefined() {
                    for item in platform::sequence(&t, c)? {
                        list.push(
                            item.as_object().ok_or_else(|| {
                                JsNativeError::typ().with_message("expected object")
                            })?,
                        );
                    }
                }
            }
            clone_value(v, &list, c)
        }),
    )
}
