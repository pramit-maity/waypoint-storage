//! Cloneable in-memory pixel data and mutable geometry values.
use super::*;
use boa_engine::{
    JsData,
    class::{Class, ClassBuilder},
};
use boa_gc::{Finalize, Trace};
#[derive(Trace, Finalize, JsData)]
struct Image {
    width: u32,
    height: u32,
    space: String,
    data: JsObject,
}
fn bad() -> JsError {
    JsNativeError::typ()
        .with_message("Invalid image dimensions or array")
        .into()
}
impl Class for Image {
    const NAME: &'static str = "ImageData";
    const LENGTH: usize = 2;
    fn init(_: &mut ClassBuilder<'_>) -> JsResult<()> {
        Ok(())
    }
    fn data_constructor(_: &JsValue, args: &[JsValue], c: &mut Context) -> JsResult<Self> {
        let dimension = |i: usize, c: &mut Context| -> JsResult<u32> {
            let n = args.get(i).ok_or_else(bad)?.to_number(c)? as u32;
            if n == 0 {
                return Err(bad());
            }
            Ok(n)
        };
        let (width, height, data, opt) =
            if let Some(obj) = args.first().and_then(JsValue::as_object) {
                let t = JsTypedArray::from_object(obj.clone())?;
                if format!("{:?}", t.kind().ok_or_else(bad)?) != "Uint8Clamped" {
                    return Err(bad());
                }
                let width = dimension(1, c)?;
                let n = t.length(c)?;
                let height = if args.get(2).is_some_and(|x| !x.is_undefined()) {
                    dimension(2, c)?
                } else {
                    (n / (width as usize * 4)) as u32
                };
                if height == 0
                    || u64::from(width) * u64::from(height) != n as u64 / 4
                    || !n.is_multiple_of(4)
                {
                    return Err(bad());
                }
                (width, height, obj, 3)
            } else {
                let width = dimension(0, c)?;
                let height = dimension(1, c)?;
                let n = u64::from(width) * u64::from(height);
                if n > 6 * MIB as u64 {
                    return Err(bad());
                }
                let data = c
                    .intrinsics()
                    .constructors()
                    .typed_uint8clamped_array()
                    .constructor()
                    .construct(&[((n * 4) as usize).into()], None, c)?;
                (width, height, data, 2)
            };
        let mut space = "srgb".to_string();
        if let Some(opts) = args.get(opt).and_then(JsValue::as_object) {
            let s = opts.get(js_string!("colorSpace"), c)?;
            if !s.is_undefined() {
                space = s.to_string(c)?.to_std_string_escaped()
            }
        }
        if !matches!(space.as_str(), "srgb" | "display-p3") {
            return Err(bad());
        }
        Ok(Self {
            width,
            height,
            space,
            data,
        })
    }
    fn object_constructor(o: &JsObject<Self>, _: &[JsValue], c: &mut Context) -> JsResult<()> {
        let (width, height, space, data) = {
            let b = o.borrow();
            let d = b.data();
            (d.width, d.height, d.space.clone(), d.data.clone())
        };
        let out = o.clone().upcast();
        for (k, v) in [
            ("width", JsValue::from(width)),
            ("height", height.into()),
            ("colorSpace", JsString::from(space.as_str()).into()),
            ("data", data.into()),
        ] {
            out.define_property_or_throw(
                JsString::from(k),
                PropertyDescriptor::builder().value(v).enumerable(true),
                c,
            )?;
        }
        Ok(())
    }
}
const POINT: [&str; 4] = ["x", "y", "z", "w"];
const RECT: [&str; 4] = ["x", "y", "width", "height"];
macro_rules! geometry_type {
    ($kind:ident,$keys:ident,$default:expr) => {
        #[derive(Trace, Finalize, JsData)]
        struct $kind([f64; 4]);
        impl Class for $kind {
            const NAME: &'static str = stringify!($kind);
            fn init(_: &mut ClassBuilder<'_>) -> JsResult<()> {
                Ok(())
            }
            fn data_constructor(_: &JsValue, a: &[JsValue], c: &mut Context) -> JsResult<Self> {
                let mut xy = [0., 0., 0., $default];
                for (i, v) in a.iter().take(4).enumerate() {
                    if !v.is_undefined() {
                        xy[i] = v.to_number(c)?
                    }
                }
                Ok(Self(xy))
            }
            fn object_constructor(
                o: &JsObject<Self>,
                _: &[JsValue],
                c: &mut Context,
            ) -> JsResult<()> {
                let xy = o.borrow().data().0;
                for (k, v) in $keys.iter().zip(xy) {
                    o.clone()
                        .upcast()
                        .create_data_property_or_throw(JsString::from(*k), v, c)?;
                }
                Ok(())
            }
        }
    };
}
geometry_type!(DOMRect, RECT, 0.);
geometry_type!(DOMPoint, POINT, 1.);
pub(super) fn install(c: &mut Context) -> JsResult<()> {
    c.register_global_class::<Image>()?;
    c.register_global_class::<DOMPoint>()?;
    c.register_global_class::<DOMRect>()
}
pub(super) fn image(
    width: u32,
    height: u32,
    space: &str,
    value: JsValue,
    c: &mut Context,
) -> JsResult<JsValue> {
    Ok(Image::from_data(
        Image {
            width,
            height,
            space: space.to_owned(),
            data: value.as_object().ok_or_else(bad)?,
        },
        c,
    )?
    .into())
}
pub(super) fn geometry(rect: bool, values: [u64; 4], c: &mut Context) -> JsResult<JsValue> {
    let xy = values.map(f64::from_bits);
    Ok(if rect {
        DOMRect::from_data(DOMRect(xy), c)?
    } else {
        DOMPoint::from_data(DOMPoint(xy), c)?
    }
    .into())
}
pub(super) fn encode(
    o: &JsObject,
    w: &mut Writer,
    c: &mut Context,
    d: usize,
) -> JsResult<Option<Node>> {
    if let Some(i) = o.downcast_ref::<Image>() {
        let (width, height, space, data) = (i.width, i.height, i.space.clone(), i.data.clone());
        drop(i);
        return Ok(Some(Node::Pixels {
            width,
            height,
            space,
            data: w.visit(&data.into(), c, d)?,
        }));
    }
    let rect = o.is::<DOMRect>();
    if !rect && !o.is::<DOMPoint>() {
        return Ok(None);
    }
    let mut values = [0; 4];
    for (i, key) in (if rect { RECT } else { POINT }).iter().enumerate() {
        values[i] = o.get(JsString::from(*key), c)?.to_number(c)?.to_bits()
    }
    Ok(Some(Node::Geometry { rect, values }))
}
