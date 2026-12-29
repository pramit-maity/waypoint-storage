//! Realm-local MessageChannel. Live endpoints never enter the persisted graph.
use super::*;
use boa_engine::{
    JsData,
    class::{Class, ClassBuilder},
    job::PromiseJob,
    object::FunctionObjectBuilder,
    property::Attribute,
};
use boa_gc::{Finalize, Gc, GcRefCell, Trace};
#[derive(Trace, Finalize, JsData, Default)]
struct Channel;
#[derive(Trace, Finalize, Default)]
struct End {
    owner: Option<JsObject>,
    handler: Option<JsObject>,
    messages: Vec<(JsValue, JsValue)>,
    scheduled: bool,
}
type Link = Gc<GcRefCell<Vec<End>>>;
#[derive(Trace, Finalize, JsData, Clone)]
struct Port {
    side: usize,
    link: Link,
}
fn endpoint(o: &JsObject) -> Option<Port> {
    let p = o.downcast_ref::<Port>()?.clone();
    let live = p.link.borrow()[p.side].owner.as_ref() == Some(o);
    live.then_some(p)
}
fn schedule(p: &Port, c: &mut Context) {
    let mut ends = p.link.borrow_mut();
    let end = &mut ends[p.side];
    if end.scheduled || end.handler.is_none() || end.messages.is_empty() {
        return;
    }
    end.scheduled = true;
    let p = p.clone();
    c.enqueue_job(
        PromiseJob::new(move |c| {
            let (owner, handler, data, ports) = {
                let mut ends = p.link.borrow_mut();
                let end = &mut ends[p.side];
                end.scheduled = false;
                let (Some(owner), Some(handler)) = (end.owner.clone(), end.handler.clone()) else {
                    return Ok(JsValue::undefined());
                };
                if end.messages.is_empty() {
                    return Ok(JsValue::undefined());
                }
                let (data, ports) = end.messages.remove(0);
                (owner, handler, data, ports)
            };
            let e = JsObject::with_object_proto(c.intrinsics());
            e.create_data_property_or_throw(js_string!("data"), data, c)?;
            e.create_data_property_or_throw(js_string!("ports"), ports, c)?;
            e.create_data_property_or_throw(js_string!("target"), owner.clone(), c)?;
            e.create_data_property_or_throw(js_string!("type"), js_string!("message"), c)?;
            let result = handler.call(&owner.into(), &[e.into()], c);
            schedule(&p, c);
            result
        })
        .into(),
    )
}
fn post(this: &JsValue, args: &[JsValue], c: &mut Context) -> JsResult<JsValue> {
    let Some(sender) = this.as_object().and_then(|o| endpoint(&o)) else {
        return Ok(JsValue::undefined());
    };
    let data = args
        .first()
        .ok_or_else(|| JsNativeError::typ().with_message("missing message"))?;
    let mut list = vec![];
    if let Some(v) = args.get(1).filter(|v| !v.is_null_or_undefined()) {
        let obj = v.as_object().ok_or_else(|| fail(c))?;
        let items = if obj.get(boa_engine::JsSymbol::iterator(), c)?.is_callable() {
            v.clone()
        } else {
            obj.get(js_string!("transfer"), c)?
        };
        if !items.is_undefined() {
            for item in platform::sequence(&items, c)? {
                let o = item.as_object().ok_or_else(|| fail(c))?;
                if Some(o.clone()) == this.as_object() {
                    return Err(fail(c));
                }
                list.push(o);
            }
        }
    }
    let (value, moved) = transfer(data, &list, c)?;
    let peer = Port {
        link: sender.link.clone(),
        side: 1 - sender.side,
    };
    let ports = JsArray::from_iter(moved, c);
    {
        let mut ends = peer.link.borrow_mut();
        let e = &mut ends[peer.side];
        if e.owner.is_none() {
            return Ok(JsValue::undefined());
        }
        e.messages.push((value, ports.into()));
    }
    schedule(&peer, c);
    Ok(JsValue::undefined())
}
impl Class for Port {
    const NAME: &'static str = "MessagePort";
    fn data_constructor(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<Self> {
        Err(JsNativeError::typ()
            .with_message("Illegal constructor")
            .into())
    }
    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        let get = FunctionObjectBuilder::new(
            class.context().realm(),
            NativeFunction::from_fn_ptr(|this, _, _| {
                Ok(this
                    .as_object()
                    .and_then(|o| endpoint(&o))
                    .and_then(|p| p.link.borrow()[p.side].handler.clone())
                    .map_or_else(JsValue::null, Into::into))
            }),
        )
        .build();
        let set = FunctionObjectBuilder::new(
            class.context().realm(),
            NativeFunction::from_fn_ptr(|this, args, c| {
                if let Some(p) = this.as_object().and_then(|o| endpoint(&o)) {
                    p.link.borrow_mut()[p.side].handler =
                        args.first().and_then(JsValue::as_callable);
                    schedule(&p, c);
                }
                Ok(JsValue::undefined())
            }),
        )
        .build();
        class.accessor(
            js_string!("onmessage"),
            Some(get),
            Some(set),
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        );
        class.method(
            js_string!("postMessage"),
            1,
            NativeFunction::from_fn_ptr(post),
        );
        class.method(
            js_string!("start"),
            0,
            NativeFunction::from_fn_ptr(|this, _, c| {
                if let Some(p) = this.as_object().and_then(|o| endpoint(&o)) {
                    schedule(&p, c)
                }
                Ok(JsValue::undefined())
            }),
        );
        class.method(
            js_string!("close"),
            0,
            NativeFunction::from_fn_ptr(|this, _, _| {
                if let Some(p) = this.as_object().and_then(|o| endpoint(&o)) {
                    p.link.borrow_mut()[p.side] = End::default()
                }
                Ok(JsValue::undefined())
            }),
        );
        Ok(())
    }
}
impl Class for Channel {
    const NAME: &'static str = "MessageChannel";
    fn init(_: &mut ClassBuilder<'_>) -> JsResult<()> {
        Ok(())
    }
    fn data_constructor(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<Self> {
        Ok(Self)
    }
    fn object_constructor(o: &JsObject<Self>, _: &[JsValue], c: &mut Context) -> JsResult<()> {
        let link = Gc::new(GcRefCell::new(vec![End::default(), End::default()]));
        for side in 0..2 {
            let port = Port::from_data(
                Port {
                    side,
                    link: link.clone(),
                },
                c,
            )?;
            link.borrow_mut()[side].owner = Some(port.clone());
            o.clone().upcast().define_property_or_throw(
                JsString::from(format!("port{}", side + 1)),
                PropertyDescriptor::builder().value(port).enumerable(true),
                c,
            )?;
        }
        Ok(())
    }
}
pub(super) fn install(c: &mut Context) -> JsResult<()> {
    c.register_global_class::<Port>()?;
    c.register_global_class::<Channel>()
}
pub(super) fn transfer(
    v: &JsValue,
    transfer: &[JsObject],
    c: &mut Context,
) -> JsResult<(JsValue, Vec<JsValue>)> {
    let mut seen = std::collections::HashSet::new();
    let mut buffers = vec![];
    let mut w = Writer::default();
    let mut moved = vec![];
    let mut pending = vec![];
    for o in transfer {
        if !seen.insert(o.clone()) {
            return Err(fail(c));
        }
        if let Some(p) = endpoint(o) {
            let new = Port::from_data(p.clone(), c)?;
            w.seen.insert(o.clone(), w.nodes.len());
            w.nodes.push(Node::Undefined);
            moved.push(JsValue::from(new.clone()));
            pending.push((o.clone(), p, new));
        } else {
            let b = JsArrayBuffer::from_object(o.clone()).map_err(|_| fail(c))?;
            if b.data().is_none() {
                return Err(fail(c));
            }
            buffers.push(b)
        }
    }
    let root = w.visit(v, c, 0)?;
    let value = decode(
        &Graph {
            root,
            nodes: w.nodes,
        },
        &moved,
        c,
    )?;
    if pending.iter().any(|(o, _, _)| endpoint(o).is_none())
        || buffers.iter().any(|b| b.data().is_none())
    {
        return Err(fail(c));
    }
    for b in buffers {
        b.detach(&JsValue::undefined())?;
    }
    for (_, p, new) in pending {
        let mut ends = p.link.borrow_mut();
        let e = &mut ends[p.side];
        e.handler = None;
        e.owner = Some(new);
    }
    Ok((value, moved))
}
