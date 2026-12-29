use super::*;
use boa_engine::{
    JsData, JsSymbol,
    class::{Class, ClassBuilder},
};
use boa_gc::{Finalize, Trace};
#[derive(Debug, Clone, Trace, Finalize, JsData)]
struct Blob {
    bytes: Vec<u8>,
    mime: String,
}
#[derive(Debug, Clone, Trace, Finalize, JsData)]
struct File {
    blob: Blob,
    name: String,
    modified: i64,
}
#[derive(Debug, Clone, Trace, Finalize, JsData)]
struct Dom {
    name: JsString,
    message: JsString,
}
fn bad() -> JsError {
    JsNativeError::typ().with_message("invalid argument").into()
}
pub(super) fn sequence(value: &JsValue, c: &mut Context) -> JsResult<Vec<JsValue>> {
    let obj = value.as_object().ok_or_else(bad)?;
    let method = obj
        .get(JsSymbol::iterator(), c)?
        .as_callable()
        .ok_or_else(bad)?;
    let it = method.call(value, &[], c)?;
    let next = it
        .as_object()
        .ok_or_else(bad)?
        .get(js_string!("next"), c)?
        .as_callable()
        .ok_or_else(bad)?;
    let mut values = vec![];
    loop {
        let step = next.call(&it, &[], c)?.as_object().ok_or_else(bad)?;
        if step.get(js_string!("done"), c)?.to_boolean() {
            break;
        }
        if values.len() >= CAP {
            return Err(fail(c));
        }
        values.push(step.get(js_string!("value"), c)?);
    }
    Ok(values)
}
fn blob(o: &JsObject) -> Option<Blob> {
    if let Some(b) = o.downcast_ref::<Blob>() {
        Some(b.clone())
    } else {
        o.downcast_ref::<File>().map(|f| f.blob.clone())
    }
}
pub(super) fn part(v: &JsValue, c: &mut Context) -> JsResult<Vec<u8>> {
    if let Some(o) = v.as_object() {
        if let Some(b) = blob(&o) {
            return Ok(b.bytes.clone());
        }
        if let Ok(b) = JsArrayBuffer::from_object(o.clone()) {
            return Ok(b.data().ok_or_else(bad)?.to_vec());
        }
        let view = if let Ok(t) = JsTypedArray::from_object(o.clone()) {
            Some((t.buffer(c)?, t.byte_offset(c)?, t.byte_length(c)?))
        } else if let Ok(t) = JsDataView::from_object(o) {
            Some((
                t.buffer(c)?,
                t.byte_offset(c)? as usize,
                t.byte_length(c)? as usize,
            ))
        } else {
            None
        };
        if let Some((buf, off, len)) = view {
            let b = JsArrayBuffer::from_object(buf.as_object().ok_or_else(bad)?)?;
            return Ok(b
                .data()
                .ok_or_else(bad)?
                .get(off..off.checked_add(len).ok_or_else(bad)?)
                .ok_or_else(bad)?
                .to_vec());
        }
    }
    Ok(v.to_string(c)?.to_std_string_lossy().into_bytes())
}
fn property(o: &JsObject, n: &str, v: impl Into<JsValue>, c: &mut Context) -> JsResult<()> {
    o.define_property_or_throw(
        JsString::from(n),
        PropertyDescriptor::builder()
            .value(v)
            .configurable(true)
            .enumerable(false)
            .writable(false),
        c,
    )?;
    Ok(())
}
fn attrs(o: &JsObject, b: &Blob, c: &mut Context) -> JsResult<()> {
    property(o, "size", b.bytes.len(), c)?;
    property(o, "type", JsString::from(b.mime.as_str()), c)
}
fn option(v: Option<&JsValue>, k: &str, c: &mut Context) -> JsResult<JsValue> {
    if let Some(v) = v.filter(|x| !x.is_null_or_undefined()) {
        v.as_object().ok_or_else(bad)?.get(JsString::from(k), c)
    } else {
        Ok(JsValue::undefined())
    }
}
fn make(args: &[JsValue], opt: usize, c: &mut Context) -> JsResult<Blob> {
    let mut bytes = vec![];
    if let Some(parts) = args.first().filter(|v| !v.is_undefined()) {
        for v in sequence(parts, c)? {
            let x = part(&v, c)?;
            if bytes.len() + x.len() > 24 * MIB {
                return Err(fail(c));
            }
            bytes.extend(x);
        }
    }
    let ty = option(args.get(opt), "type", c)?;
    let mut mime = if ty.is_undefined() {
        String::new()
    } else {
        ty.to_string(c)?.to_std_string_lossy().to_ascii_lowercase()
    };
    if !mime.bytes().all(|b| (32..=126).contains(&b)) {
        mime.clear()
    }
    Ok(Blob { bytes, mime })
}
impl Class for Blob {
    const NAME: &'static str = "Blob";
    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        class.method(
            js_string!("slice"),
            0,
            NativeFunction::from_fn_ptr(|this, args, c| {
                let b = this.as_object().and_then(|o| blob(&o)).ok_or_else(bad)?;
                let mut at = |i: usize, default: usize| -> JsResult<usize> {
                    let Some(v) = args.get(i).filter(|v| !v.is_undefined()) else {
                        return Ok(default);
                    };
                    let n = v.to_number(c)? as i64;
                    Ok(if n < 0 {
                        b.bytes.len().saturating_sub(n.unsigned_abs() as usize)
                    } else {
                        (n as usize).min(b.bytes.len())
                    })
                };
                let from = at(0, 0)?;
                let to = at(1, b.bytes.len())?.max(from);
                let mime = if let Some(v) = args.get(2).filter(|v| !v.is_undefined()) {
                    let m = v.to_string(c)?.to_std_string_lossy().to_ascii_lowercase();
                    if m.bytes().all(|b| (32..=126).contains(&b)) {
                        m
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                };
                Ok(Blob::from_data(
                    Blob {
                        bytes: b.bytes[from..to].to_vec(),
                        mime,
                    },
                    c,
                )?
                .into())
            }),
        );
        class.method(
            js_string!("bytes"),
            0,
            NativeFunction::from_fn_ptr(|this, _, c| {
                let b = this.as_object().and_then(|o| blob(&o)).ok_or_else(bad)?;
                let buf = buffer(&STANDARD.encode(&b.bytes), c)?;
                let v = view("Uint8Array", buf.into(), 0, b.bytes.len(), c)?;
                Ok(JsPromise::resolve(v, c)?.into())
            }),
        );
        class.method(
            js_string!("arrayBuffer"),
            0,
            NativeFunction::from_fn_ptr(|this, _, c| {
                let b = this.as_object().and_then(|o| blob(&o)).ok_or_else(bad)?;
                let v = buffer(&STANDARD.encode(&b.bytes), c)?;
                Ok(JsPromise::resolve(v, c)?.into())
            }),
        );
        class.method(
            js_string!("text"),
            0,
            NativeFunction::from_fn_ptr(|this, _, c| {
                let b = this.as_object().and_then(|o| blob(&o)).ok_or_else(bad)?;
                Ok(JsPromise::resolve(
                    JsString::from(String::from_utf8_lossy(&b.bytes).as_ref()),
                    c,
                )?
                .into())
            }),
        );
        Ok(())
    }
    fn data_constructor(_: &JsValue, a: &[JsValue], c: &mut Context) -> JsResult<Self> {
        make(a, 1, c)
    }
    fn object_constructor(o: &JsObject<Self>, _: &[JsValue], c: &mut Context) -> JsResult<()> {
        let b = o.borrow().data().clone();
        attrs(&o.clone().upcast(), &b, c)
    }
}
impl Class for File {
    const NAME: &'static str = "File";
    const LENGTH: usize = 2;
    fn init(_: &mut ClassBuilder<'_>) -> JsResult<()> {
        Ok(())
    }
    fn data_constructor(_: &JsValue, a: &[JsValue], c: &mut Context) -> JsResult<Self> {
        if a.len() < 2 || a[0].is_undefined() {
            return Err(bad());
        }
        let blob = make(a, 2, c)?;
        let name = a[1].to_string(c)?.to_std_string_lossy();
        let lm = option(a.get(2), "lastModified", c)?;
        let modified = if lm.is_undefined() {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64
        } else {
            lm.to_number(c)? as i64
        };
        Ok(Self {
            blob,
            name,
            modified,
        })
    }
    fn object_constructor(o: &JsObject<Self>, _: &[JsValue], c: &mut Context) -> JsResult<()> {
        let f = o.borrow().data().clone();
        let o = o.clone().upcast();
        attrs(&o, &f.blob, c)?;
        property(&o, "name", JsString::from(f.name.as_str()), c)?;
        property(&o, "lastModified", f.modified as f64, c)
    }
}
impl Class for Dom {
    const NAME: &'static str = "DOMException";
    fn init(_: &mut ClassBuilder<'_>) -> JsResult<()> {
        Ok(())
    }
    fn data_constructor(_: &JsValue, a: &[JsValue], c: &mut Context) -> JsResult<Self> {
        let mut arg = |i: usize, d: &str| {
            a.get(i)
                .filter(|v| !v.is_undefined())
                .map_or_else(|| Ok(JsString::from(d)), |v| v.to_string(c))
        };
        Ok(Self {
            message: arg(0, "")?,
            name: arg(1, "Error")?,
        })
    }
    fn object_constructor(o: &JsObject<Self>, _: &[JsValue], c: &mut Context) -> JsResult<()> {
        let d = o.borrow().data().clone();
        let o = o.clone().upcast();
        let code = match d.name.to_std_string_escaped().as_str() {
            "IndexSizeError" => 1,
            "HierarchyRequestError" => 3,
            "WrongDocumentError" => 4,
            "InvalidCharacterError" => 5,
            "NoModificationAllowedError" => 7,
            "NotFoundError" => 8,
            "NotSupportedError" => 9,
            "InUseAttributeError" => 10,
            "InvalidStateError" => 11,
            "SyntaxError" => 12,
            "InvalidModificationError" => 13,
            "NamespaceError" => 14,
            "InvalidAccessError" => 15,
            "TypeMismatchError" => 17,
            "SecurityError" => 18,
            "NetworkError" => 19,
            "AbortError" => 20,
            "URLMismatchError" => 21,
            "QuotaExceededError" => 22,
            "TimeoutError" => 23,
            "InvalidNodeTypeError" => 24,
            "DataCloneError" => 25,
            _ => 0,
        };
        property(&o, "code", code, c)?;
        property(&o, "name", d.name.clone(), c)?;
        property(&o, "message", d.message.clone(), c)
    }
}
pub(super) fn error(c: &mut Context) -> JsResult<JsObject> {
    Dom::from_data(
        Dom {
            name: js_string!("DataCloneError"),
            message: js_string!("Value cannot be cloned"),
        },
        c,
    )
}
pub(super) fn encode(o: &JsObject) -> Option<Node> {
    if let Some(f) = o.downcast_ref::<File>() {
        return Some(Node::File {
            name: f.name.clone(),
            modified: f.modified,
            mime: f.blob.mime.clone(),
            base64: STANDARD.encode(&f.blob.bytes),
        });
    }
    if let Some(d) = o.downcast_ref::<Dom>() {
        return Some(Node::DomException {
            name: d.name.iter().collect(),
            message: d.message.iter().collect(),
        });
    }
    o.downcast_ref::<Blob>().map(|b| Node::Blob {
        mime: b.mime.clone(),
        base64: STANDARD.encode(&b.bytes),
    })
}
pub(super) fn decode(n: &Node, c: &mut Context) -> JsResult<JsValue> {
    let blob = |mime: &String, b64: &String| -> JsResult<Blob> {
        Ok(Blob {
            mime: mime.clone(),
            bytes: STANDARD.decode(b64).map_err(|_| bad())?,
        })
    };
    match n {
        Node::File {
            name,
            modified,
            mime,
            base64,
        } => Ok(File::from_data(
            File {
                blob: blob(mime, base64)?,
                name: name.clone(),
                modified: *modified,
            },
            c,
        )?
        .into()),
        Node::Blob { mime, base64 } => Ok(Blob::from_data(blob(mime, base64)?, c)?.into()),
        Node::DomException { name, message } => Ok(Dom::from_data(
            Dom {
                name: js(name),
                message: js(message),
            },
            c,
        )?
        .into()),
        _ => Err(bad()),
    }
}
struct Getters {
    resizable: JsObject,
    maximum: JsObject,
}
pub(super) fn maximum(o: &JsObject, c: &mut Context) -> JsResult<Option<u64>> {
    let Some(g) = c.get_data::<Getters>() else {
        return Ok(None);
    };
    let (test, max) = (g.resizable.clone(), g.maximum.clone());
    let v = o.clone().into();
    if !test.call(&v, &[], c)?.to_boolean() {
        return Ok(None);
    }
    Ok(Some(max.call(&v, &[], c)?.to_number(c)? as u64))
}
pub(super) fn install(c: &mut Context) -> JsResult<()> {
    let proto = c.intrinsics().constructors().array_buffer().prototype();
    let getter = |s: &str| {
        proto
            .borrow()
            .properties()
            .get(&PropertyKey::from(JsString::from(s)))
            .and_then(|p| p.get().and_then(JsValue::as_callable))
            .ok_or_else(bad)
    };
    c.insert_data(Getters {
        resizable: getter("resizable")?,
        maximum: getter("maxByteLength")?,
    });
    c.register_global_class::<Blob>()?;
    c.register_global_class::<File>()?;
    c.register_global_class::<Dom>()?;
    c.get_global_class::<File>()
        .ok_or_else(bad)?
        .prototype()
        .set_prototype(Some(
            c.get_global_class::<Blob>().ok_or_else(bad)?.prototype(),
        ));
    c.get_global_class::<Dom>()
        .ok_or_else(bad)?
        .prototype()
        .set_prototype(Some(c.intrinsics().constructors().error().prototype()));
    Ok(())
}
