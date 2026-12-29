//! Single-store Promise adapter, restricted to one trusted document context.
use super::*;
use crate::{
    Batch,
    indexed::Action,
    scheduler::{Mode, Scheduler},
};
use serde_json::{Value, json};
struct Binding {
    service: Scheduler,
    scope: Batch,
    db: String,
    store: String,
}
#[derive(Clone, Copy)]
enum Operation {
    Get,
    Put,
    Delete,
}
fn bad() -> JsError {
    JsNativeError::typ().with_message("DataError").into()
}
pub(super) fn key(v: &JsValue, c: &mut Context, depth: usize) -> JsResult<Value> {
    if depth > 48 {
        return Err(bad());
    }
    if let Some(n) = v.as_number().filter(|n| n.is_finite()) {
        return Ok(json!(n));
    }
    if let Some(s) = v.as_string() {
        return Ok(json!(s.to_std_string().map_err(|_| bad())?));
    }
    let o = v.as_object().ok_or_else(bad)?;
    if let Ok(a) = JsArray::from_object(o.clone()) {
        let len = a.length(c)?;
        if len > 1024 {
            return Err(bad());
        }
        let mut out = vec![];
        for i in 0..len {
            out.push(key(&a.get(i, c)?, c, depth + 1)?)
        }
        return Ok(Value::Array(out));
    }
    if let Ok(d) = JsDate::from_object(o.clone()) {
        let ms = d
            .get_time(c)?
            .as_number()
            .filter(|n| n.is_finite())
            .ok_or_else(bad)?;
        return Ok(json!({"$date":ms}));
    }
    if JsArrayBuffer::from_object(o.clone()).is_ok()
        || JsDataView::from_object(o.clone()).is_ok()
        || JsTypedArray::from_object(o).is_ok()
    {
        return Ok(json!({"$binary":STANDARD.encode(platform::part(v,c)?)}));
    }
    Err(bad())
}
fn backend(e: crate::Error) -> JsError {
    JsNativeError::error().with_message(e.to_string()).into()
}
fn call(op: Operation, args: &[JsValue], c: &mut Context) -> JsResult<JsValue> {
    let k = key(args.first().ok_or_else(bad)?, c, 0)?;
    let graph = if matches!(op, Operation::Put) {
        Some(serialize(args.get(1).ok_or_else(bad)?, c)?)
    } else {
        None
    };
    let b = c.get_data::<Binding>().ok_or_else(bad)?;
    let scope = Batch {
        url: b.scope.url.clone(),
        top: b.scope.top.clone(),
        tab: b.scope.tab,
        ops: vec![],
    };
    let mode = if matches!(op, Operation::Get) {
        Mode::ReadOnly
    } else {
        Mode::ReadWrite
    };
    let ticket = b
        .service
        .begin(scope, &b.db, &[&b.store], mode)
        .map_err(backend)?;
    let store = b.store.clone();
    let req = match op {
        Operation::Get => Action::Get { store, key: k },
        Operation::Put => Action::PutClone {
            store,
            key: k,
            graph: graph.ok_or_else(bad)?,
        },
        Operation::Delete => Action::Delete { store, key: k },
    };
    let promise = JsPromise::from_async_fn(
        async move |realm| {
            let mut tx = ticket.wait().await.map_err(backend)?;
            let out = tx.request(req).await.map_err(backend)?;
            tx.commit().await.map_err(backend)?;
            let c = &mut realm.borrow_mut();
            if matches!(op, Operation::Get) && !out.is_null() {
                let graph = serde_json::from_value(out["$clone"].clone()).map_err(|_| fail(c))?;
                deserialize(&graph, c)
            } else {
                Ok(JsValue::undefined())
            }
        },
        c,
    );
    Ok(promise.into())
}
/// Use a fresh dedicated context per document. Only supports out-of-line keys.
pub fn bind(
    c: &mut Context,
    service: Scheduler,
    scope: Batch,
    db: &str,
    store: &str,
) -> JsResult<()> {
    if !scope.ops.is_empty() || c.has_data::<Binding>() {
        return Err(bad());
    }
    crate::Context::new(&scope, crate::now()).map_err(backend)?;
    c.insert_data(Binding {
        service,
        scope,
        db: db.into(),
        store: store.into(),
    });
    c.register_global_builtin_callable(
        js_string!("waypointGet"),
        1,
        NativeFunction::from_fn_ptr(|_, a, c| call(Operation::Get, a, c)),
    )?;
    c.register_global_builtin_callable(
        js_string!("waypointPut"),
        2,
        NativeFunction::from_fn_ptr(|_, a, c| call(Operation::Put, a, c)),
    )?;
    c.register_global_builtin_callable(
        js_string!("waypointDelete"),
        1,
        NativeFunction::from_fn_ptr(|_, a, c| call(Operation::Delete, a, c)),
    )
}
