//! Browser-shaped IndexedDB bindings for one trusted document in a Boa context.
//! Request and transaction work is queued, never run in a JS method's call stack.
use super::*;
use crate::{
    Batch, Error,
    indexed::{self, Action, Index, KeyPath, Range, Select, StoreSpec},
    scheduler::{Mode, Scheduler, Transaction},
};
use boa_engine::{JsData, job::NativeAsyncJob, object::FunctionObjectBuilder, property::Attribute};
use boa_gc::{Finalize, Gc, GcRefCell, Trace};
use serde_json::{Value, json};
use std::{cell::RefCell, cmp::Ordering, collections::VecDeque};
type Realm<'a> = RefCell<&'a mut Context>;
struct Open {
    request: JsObject,
    name: String,
    version: Option<u64>,
    delete: bool,
    notified: bool,
}
struct Host {
    service: Scheduler,
    scope: Batch,
    live: RefCell<Vec<JsObject>>,
    opens: RefCell<VecDeque<Open>>,
    busy: std::cell::Cell<bool>,
}
impl Host {
    fn batch(&self) -> Batch {
        Batch {
            url: self.scope.url.clone(),
            top: self.scope.top.clone(),
            tab: self.scope.tab,
            ops: vec![],
        }
    }
}
#[derive(Trace, Finalize, JsData)]
struct Object {
    kind: Gc<GcRefCell<Kind>>,
    listeners: GcRefCell<Vec<(String, JsObject)>>,
}
#[derive(Trace, Finalize)]
enum Kind {
    Plain,
    Event {
        prevented: bool,
        stopped: bool,
        cancelable: bool,
    },
    Db {
        name: String,
        #[unsafe_ignore_trace]
        stores: Vec<StoreSpec>,
        version: u64,
        closed: bool,
        upgrade: Option<JsObject>,
    },
    Tx {
        db: JsObject,
        names: Vec<String>,
        #[unsafe_ignore_trace]
        mode: Mode,
        queue: VecDeque<Work>,
        abort: bool,
        sealed: bool,
        finished: bool,
    },
    Source {
        tx: JsObject,
        store: String,
        index: Option<String>,
    },
    Cursor {
        source: JsObject,
        req: JsObject,
        #[unsafe_ignore_trace]
        spec: CursorSpec,
        active: bool,
    },
    Keys(#[unsafe_ignore_trace] Range),
}
#[derive(Trace, Finalize)]
struct Work {
    request: JsObject,
    source: JsObject,
    #[unsafe_ignore_trace]
    action: Action,
    #[unsafe_ignore_trace]
    result: Output,
}
#[derive(Clone)]
struct CursorSpec {
    range: Range,
    reverse: bool,
    unique: bool,
    only_keys: bool,
    after: Option<(Value, Value)>,
    skip: usize,
    seek: Option<Value>,
}
enum Output {
    Record,
    Records,
    Key,
    Keys,
    Void,
    Cursor(CursorSpec),
}
fn err(s: &'static str) -> JsError {
    JsNativeError::error().with_message(s).into()
}
fn state(o: &JsObject) -> JsResult<Gc<GcRefCell<Kind>>> {
    o.downcast_ref::<Object>()
        .map(|v| v.kind.clone())
        .ok_or_else(|| err("InvalidStateError"))
}
fn host(c: &Context) -> JsResult<&Host> {
    c.get_data::<Host>().ok_or_else(|| err("InvalidStateError"))
}
fn string(s: &str) -> JsValue {
    JsString::from(s).into()
}
fn text(v: &JsValue, c: &mut Context) -> JsResult<String> {
    v.to_string(c)?
        .to_std_string()
        .map_err(|_| err("DataError"))
}
fn arg(a: &[JsValue], i: usize) -> JsResult<&JsValue> {
    a.get(i)
        .ok_or_else(|| JsNativeError::typ().with_message("Missing argument").into())
}
fn prop(o: &JsObject, k: &str, v: impl Into<JsValue>, c: &mut Context) -> JsResult<()> {
    o.create_data_property_or_throw(JsString::from(k), v, c)?;
    Ok(())
}
fn get(o: &JsObject, k: &str, c: &mut Context) -> JsResult<JsValue> {
    o.get(JsString::from(k), c)
}
fn option(o: Option<&JsValue>, k: &str, c: &mut Context) -> JsResult<JsValue> {
    if let Some(o) = o.and_then(JsValue::as_object) {
        get(&o, k, c)
    } else {
        Ok(JsValue::undefined())
    }
}
fn obj(kind: Kind, methods: &[&'static str], c: &mut Context) -> JsResult<JsObject> {
    let o = JsObject::from_proto_and_data(
        c.intrinsics().constructors().object().prototype(),
        Object {
            kind: Gc::new(GcRefCell::new(kind)),
            listeners: GcRefCell::default(),
        },
    );
    for &name in methods
        .iter()
        .chain(["addEventListener", "removeEventListener"].iter())
    {
        let f = FunctionObjectBuilder::new(
            c.realm(),
            NativeFunction::from_copy_closure(move |this, a, c| {
                let o = this.as_object().ok_or_else(|| err("InvalidStateError"))?;
                method(name, &o, a, c).map_err(|ex| {
                    let Some(native) = ex.as_native() else {
                        return ex;
                    };
                    let n = native.message();
                    if n == "TypeError" {
                        return JsNativeError::typ().with_message("Invalid argument").into();
                    }
                    if matches!(
                        n,
                        "DataError"
                            | "InvalidStateError"
                            | "TransactionInactiveError"
                            | "NotFoundError"
                            | "ReadOnlyError"
                            | "ConstraintError"
                            | "InvalidAccessError"
                    ) {
                        return error_obj(n, c).map(JsError::from_opaque).unwrap_or(ex);
                    }
                    ex
                })
            }),
        )
        .name(JsString::from(name))
        .build();
        prop(&o, name, f, c)?;
    }
    Ok(o)
}
fn request(source: JsValue, tx: JsValue, c: &mut Context) -> JsResult<JsObject> {
    let q = obj(Kind::Plain, &[], c)?;
    prop(&q, "readyState", string("pending"), c)?;
    prop(&q, "source", source, c)?;
    prop(&q, "transaction", tx, c)?;
    Ok(q)
}
fn event(
    chain: &[&JsObject],
    name: &str,
    versions: Option<(u64, Option<u64>)>,
    c: &mut Context,
) -> JsResult<bool> {
    let cancelable = name == "error";
    let e = obj(
        Kind::Event {
            prevented: false,
            stopped: false,
            cancelable,
        },
        &["preventDefault", "stopPropagation"],
        c,
    )?;
    prop(&e, "type", string(name), c)?;
    prop(&e, "cancelable", cancelable, c)?;
    prop(&e, "bubbles", matches!(name, "error" | "abort"), c)?;
    prop(&e, "target", chain[0].clone(), c)?;
    prop(&e, "defaultPrevented", false, c)?;
    if let Some((old, new)) = versions {
        prop(&e, "oldVersion", old as f64, c)?;
        prop(
            &e,
            "newVersion",
            new.map_or_else(JsValue::null, |n| (n as f64).into()),
            c,
        )?;
    }
    for o in chain {
        prop(&e, "currentTarget", (*o).clone(), c)?;
        let mut calls = vec![];
        if let Some(callback) = get(o, &format!("on{name}"), c)?.as_callable() {
            calls.push(callback)
        }
        if let Some(data) = o.downcast_ref::<Object>() {
            for (n, f) in data.listeners.borrow().iter() {
                if n == name {
                    calls.push(f.clone())
                }
            }
        }
        for f in calls {
            f.call(&(*o).clone().into(), &[e.clone().into()], c)?;
        }
        if matches!(*state(&e)?.borrow(), Kind::Event { stopped: true, .. }) {
            break;
        }
    }
    prop(&e, "currentTarget", JsValue::null(), c)?;
    let canceled = matches!(
        *state(&e)?.borrow(),
        Kind::Event {
            prevented: true,
            ..
        }
    );
    Ok(canceled)
}
fn error_obj(name: &str, c: &mut Context) -> JsResult<JsValue> {
    platform::decode(
        &Node::DomException {
            name: name.encode_utf16().collect(),
            message: name.encode_utf16().collect(),
        },
        c,
    )
}
fn finish(q: &JsObject, v: JsValue, c: &mut Context) -> JsResult<()> {
    prop(q, "result", v, c)?;
    prop(q, "error", JsValue::null(), c)?;
    prop(q, "readyState", string("done"), c)?;
    event(&[q], "success", None, c)?;
    Ok(())
}
fn failure(path: &[&JsObject], name: &str, c: &mut Context) -> JsResult<bool> {
    prop(path[0], "result", JsValue::undefined(), c)?;
    prop(path[0], "error", error_obj(name, c)?, c)?;
    prop(path[0], "readyState", string("done"), c)?;
    event(path, "error", None, c)
}
fn strings(names: &[String], c: &mut Context) -> JsValue {
    let mut names = names.to_vec();
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    JsArray::from_iter(names.iter().map(|s| string(s)), c).into()
}
fn names(db: &JsObject, c: &mut Context) -> JsResult<()> {
    let list = match &*state(db)?.borrow() {
        Kind::Db { stores, .. } => stores.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
        _ => return Err(err("InvalidStateError")),
    };
    prop(db, "objectStoreNames", strings(&list, c), c)
}
fn transaction(
    db: &JsObject,
    names: Vec<String>,
    mode: Mode,
    c: &mut Context,
) -> JsResult<JsObject> {
    let t = obj(
        Kind::Tx {
            db: db.clone(),
            names: names.clone(),
            mode,
            queue: VecDeque::new(),
            abort: false,
            sealed: false,
            finished: false,
        },
        &["objectStore", "abort", "commit"],
        c,
    )?;
    prop(&t, "db", db.clone(), c)?;
    prop(&t, "objectStoreNames", strings(&names, c), c)?;
    prop(
        &t,
        "mode",
        string(match mode {
            Mode::ReadOnly => "readonly",
            Mode::ReadWrite => "readwrite",
            Mode::VersionChange => "versionchange",
        }),
        c,
    )?;
    prop(&t, "error", JsValue::null(), c)?;
    Ok(t)
}
fn tx_info(tx: &JsObject) -> JsResult<(JsObject, Mode, Vec<String>)> {
    match &*state(tx)?.borrow() {
        Kind::Tx {
            db,
            mode,
            names,
            abort: false,
            sealed: false,
            finished: false,
            ..
        } => Ok((db.clone(), *mode, names.clone())),
        _ => Err(err("TransactionInactiveError")),
    }
}
fn queue(tx: &JsObject, w: Work) -> JsResult<JsValue> {
    tx_info(tx)?;
    let q = w.request.clone();
    if let Kind::Tx { queue, .. } = &mut *state(tx)?.borrow_mut() {
        queue.push_back(w)
    }
    Ok(q.into())
}
fn db_info(db: &JsObject) -> JsResult<(String, Vec<StoreSpec>, Option<JsObject>)> {
    match &*state(db)?.borrow() {
        Kind::Db {
            name,
            stores,
            closed: false,
            upgrade,
            ..
        } => Ok((name.clone(), stores.clone(), upgrade.clone())),
        _ => Err(err("InvalidStateError")),
    }
}
fn path(v: &JsValue, c: &mut Context) -> JsResult<KeyPath> {
    if v.as_object().is_some_and(|o| o.is_array()) {
        Ok(KeyPath::Compound(
            platform::sequence(v, c)?
                .iter()
                .map(|i| text(i, c))
                .collect::<JsResult<Vec<_>>>()?,
        ))
    } else {
        Ok(KeyPath::Single(text(v, c)?))
    }
}
fn source(
    tx: &JsObject,
    store: String,
    index: Option<String>,
    c: &mut Context,
) -> JsResult<JsObject> {
    let (db, _, allowed) = tx_info(tx)?;
    if !allowed.contains(&store) {
        return Err(err("NotFoundError"));
    }
    let spec = db_info(&db)?
        .1
        .into_iter()
        .find(|s| s.name == store)
        .ok_or_else(|| err("NotFoundError"))?;
    let mut methods = vec![
        "get",
        "getKey",
        "getAll",
        "getAllKeys",
        "count",
        "openCursor",
        "openKeyCursor",
    ];
    if index.is_none() {
        methods.extend([
            "put",
            "add",
            "delete",
            "clear",
            "index",
            "createIndex",
            "deleteIndex",
        ])
    }
    let o = obj(
        Kind::Source {
            tx: tx.clone(),
            store: store.clone(),
            index: index.clone(),
        },
        &methods,
        c,
    )?;
    prop(&o, "name", string(index.as_ref().unwrap_or(&store)), c)?;
    prop(&o, "transaction", tx.clone(), c)?;
    if let Some(i) = index {
        let idx = spec
            .indexes
            .iter()
            .find(|x| x.name == i)
            .ok_or_else(|| err("NotFoundError"))?;
        prop(&o, "keyPath", JsValue::from_json(&json!(idx.path), c)?, c)?;
        prop(&o, "unique", idx.unique, c)?;
        prop(&o, "multiEntry", idx.multi, c)?;
    } else {
        prop(
            &o,
            "keyPath",
            JsValue::from_json(&json!(spec.key_path), c)?,
            c,
        )?;
        prop(&o, "autoIncrement", spec.auto, c)?;
        prop(
            &o,
            "indexNames",
            strings(
                &spec.indexes.into_iter().map(|i| i.name).collect::<Vec<_>>(),
                c,
            ),
            c,
        )?;
    }
    Ok(o)
}
fn key(v: &JsValue, c: &mut Context) -> JsResult<Value> {
    super::async_store::key(v, c, 0)
}
fn range(v: Option<&JsValue>, c: &mut Context) -> JsResult<Range> {
    let Some(v) = v.filter(|v| !v.is_null_or_undefined()) else {
        return Ok(Range::default());
    };
    if let Some(o) = v.as_object()
        && let Ok(s) = state(&o)
        && let Kind::Keys(r) = &*s.borrow()
    {
        return Ok(r.clone());
    }
    let k = key(v, c)?;
    Ok(Range {
        lower: Some(k.clone()),
        upper: Some(k),
        ..Range::default()
    })
}
fn key_js(v: &Value, c: &mut Context) -> JsResult<JsValue> {
    if let Some(ms) = v.get("$date").and_then(Value::as_f64) {
        return Ok(c
            .intrinsics()
            .constructors()
            .date()
            .constructor()
            .construct(&[ms.into()], None, c)?
            .into());
    }
    if let Some(s) = v.get("$binary").and_then(Value::as_str) {
        return Ok(buffer(s, c)?.into());
    }
    if let Some(a) = v.as_array() {
        let mut keys = vec![];
        for x in a {
            keys.push(key_js(x, c)?)
        }
        return Ok(JsArray::from_iter(keys, c).into());
    }
    JsValue::from_json(v, c)
}
fn data(v: &Value, c: &mut Context) -> JsResult<JsValue> {
    if let Some(raw) = v.get("$clone") {
        deserialize(
            &serde_json::from_value(raw.clone()).map_err(|_| fail(c))?,
            c,
        )
    } else if v.is_null() {
        Ok(JsValue::undefined())
    } else {
        JsValue::from_json(v, c)
    }
}
fn source_info(o: &JsObject) -> JsResult<(JsObject, String, Option<String>)> {
    match &*state(o)?.borrow() {
        Kind::Source { tx, store, index } => Ok((tx.clone(), store.clone(), index.clone())),
        _ => Err(err("InvalidStateError")),
    }
}
fn cursor_work(o: &JsObject, q: JsObject, spec: CursorSpec) -> JsResult<JsValue> {
    let (tx, store, index) = source_info(o)?;
    let action = Action::Query {
        store,
        index,
        range: spec.range.clone(),
        reverse: spec.reverse,
        unique: spec.unique,
        limit: None,
        offset: 0,
        select: Select::Records,
    };
    queue(
        &tx,
        Work {
            request: q,
            source: o.clone(),
            action,
            result: Output::Cursor(spec),
        },
    )
}
fn read_result(w: &Work, v: &Value, c: &mut Context) -> JsResult<JsValue> {
    match &w.result {
        Output::Void => Ok(JsValue::undefined()),
        Output::Key if v.is_null() => Ok(JsValue::undefined()),
        Output::Key => key_js(v, c),
        Output::Record => data(v, c),
        Output::Keys | Output::Records => {
            let mut out = vec![];
            for item in v.as_array().ok_or_else(|| err("DataError"))? {
                out.push(if matches!(w.result, Output::Keys) {
                    key_js(item, c)?
                } else {
                    data(item, c)?
                });
            }
            Ok(JsArray::from_iter(out, c).into())
        }
        Output::Cursor(spec) => {
            let mut skip = spec.skip;
            for row in v.as_array().ok_or_else(|| err("DataError"))? {
                let k = &row["key"];
                let pk = &row["primary"];
                if let Some((last, primary)) = &spec.after {
                    let mut cmp = indexed::compare(k, last).map_err(|_| err("DataError"))?;
                    if cmp == Ordering::Equal && !spec.unique {
                        cmp = indexed::compare(pk, primary).map_err(|_| err("DataError"))?
                    }
                    if cmp == Ordering::Equal || cmp.is_lt() != spec.reverse {
                        continue;
                    }
                }
                if let Some(seek) = &spec.seek {
                    let cmp = indexed::compare(k, seek).map_err(|_| err("DataError"))?;
                    if cmp != Ordering::Equal && cmp.is_lt() != spec.reverse {
                        continue;
                    }
                }
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                let mut next = spec.clone();
                next.after = Some((k.clone(), pk.clone()));
                next.skip = 0;
                next.seek = None;
                let cursor = obj(
                    Kind::Cursor {
                        source: w.source.clone(),
                        req: w.request.clone(),
                        spec: next,
                        active: true,
                    },
                    &["continue", "advance", "update", "delete"],
                    c,
                )?;
                prop(&cursor, "source", w.source.clone(), c)?;
                prop(&cursor, "key", key_js(k, c)?, c)?;
                prop(&cursor, "primaryKey", key_js(pk, c)?, c)?;
                prop(
                    &cursor,
                    "direction",
                    string(match (spec.reverse, spec.unique) {
                        (false, false) => "next",
                        (false, true) => "nextunique",
                        (true, false) => "prev",
                        (true, true) => "prevunique",
                    }),
                    c,
                )?;
                if !spec.only_keys {
                    prop(&cursor, "value", data(&row["value"], c)?, c)?
                }
                return Ok(cursor.into());
            }
            Ok(JsValue::null())
        }
    }
}

fn method(name: &str, o: &JsObject, a: &[JsValue], c: &mut Context) -> JsResult<JsValue> {
    let undefined = JsValue::undefined();
    match name {
        "addEventListener" | "removeEventListener" => {
            let k = text(arg(a, 0)?, c)?;
            if let Some(f) = arg(a, 1)?.as_callable() {
                let data = o
                    .downcast_ref::<Object>()
                    .ok_or_else(|| err("InvalidStateError"))?;
                let mut list = data.listeners.borrow_mut();
                list.retain(|(n, l)| n != &k || l != &f);
                if name == "addEventListener" {
                    list.push((k, f))
                }
            }
            Ok(undefined)
        }
        "preventDefault" | "stopPropagation" => {
            if let Kind::Event {
                prevented,
                stopped,
                cancelable,
            } = &mut *state(o)?.borrow_mut()
            {
                if name == "stopPropagation" {
                    *stopped = true
                } else if *cancelable {
                    *prevented = true;
                    prop(o, "defaultPrevented", true, c)?
                }
            }
            Ok(undefined)
        }
        "open" | "deleteDatabase" => {
            let name_db = text(arg(a, 0)?, c)?;
            let delete = name == "deleteDatabase";
            let version = if !delete && a.get(1).is_some_and(|v| !v.is_undefined()) {
                let n = a[1].to_number(c)?;
                if !n.is_finite() || !(1.0..9007199254740992.0).contains(&n) {
                    return Err(err("TypeError"));
                }
                Some(n as u64)
            } else {
                None
            };
            let q = request(JsValue::null(), JsValue::null(), c)?;
            host(c)?.opens.borrow_mut().push_back(Open {
                request: q.clone(),
                name: name_db,
                version,
                delete,
                notified: false,
            });
            pump(c)?;
            Ok(q.into())
        }
        "databases" => {
            let binding = host(c)?;
            let service = binding.service.clone();
            let mut scope = binding.batch();
            scope.ops.push(crate::Op::Databases);
            let promise = JsPromise::from_async_fn(
                async move |realm| {
                    let rows = service
                        .apply(scope)
                        .await
                        .map_err(|_| err("InvalidStateError"))?;
                    JsValue::from_json(&rows.results[0], &mut realm.borrow_mut())
                },
                c,
            );
            Ok(promise.into())
        }
        "cmp" => Ok(
            (indexed::compare(&key(arg(a, 0)?, c)?, &key(arg(a, 1)?, c)?)
                .map_err(|_| err("DataError"))? as i32)
                .into(),
        ),
        "only" | "bound" | "lowerBound" | "upperBound" => {
            let k = key(arg(a, 0)?, c)?;
            let mut r = Range::default();
            match name {
                "only" => {
                    r.lower = Some(k.clone());
                    r.upper = Some(k)
                }
                "bound" => {
                    r.lower = Some(k);
                    r.upper = Some(key(arg(a, 1)?, c)?);
                    r.lower_open = a.get(2).is_some_and(JsValue::to_boolean);
                    r.upper_open = a.get(3).is_some_and(JsValue::to_boolean)
                }
                "lowerBound" => {
                    r.lower = Some(k);
                    r.lower_open = a.get(1).is_some_and(JsValue::to_boolean)
                }
                _ => {
                    r.upper = Some(k);
                    r.upper_open = a.get(1).is_some_and(JsValue::to_boolean)
                }
            }
            if let (Some(l), Some(h)) = (&r.lower, &r.upper) {
                let cmp = indexed::compare(l, h).map_err(|_| err("DataError"))?;
                if cmp.is_gt() || (cmp.is_eq() && (r.lower_open || r.upper_open)) {
                    return Err(err("DataError"));
                }
            }
            let result = obj(Kind::Keys(r.clone()), &["includes"], c)?;
            for (k, v) in [("lower", r.lower), ("upper", r.upper)] {
                prop(
                    &result,
                    k,
                    if let Some(v) = v {
                        key_js(&v, c)?
                    } else {
                        undefined.clone()
                    },
                    c,
                )?
            }
            prop(&result, "lowerOpen", r.lower_open, c)?;
            prop(&result, "upperOpen", r.upper_open, c)?;
            Ok(result.into())
        }
        "includes" => {
            let k = key(arg(a, 0)?, c)?;
            let s = state(o)?;
            let r = s.borrow();
            let Kind::Keys(r) = &*r else {
                return Err(err("DataError"));
            };
            let lo = r.lower.as_ref().is_none_or(|l| {
                indexed::compare(&k, l).is_ok_and(|v| v.is_gt() || v.is_eq() && !r.lower_open)
            });
            let hi = r.upper.as_ref().is_none_or(|l| {
                indexed::compare(&k, l).is_ok_and(|v| v.is_lt() || v.is_eq() && !r.upper_open)
            });
            Ok((lo && hi).into())
        }
        "close" => {
            if let Kind::Db { closed, .. } = &mut *state(o)?.borrow_mut() {
                *closed = true
            }
            host(c)?.live.borrow_mut().retain(|db| db != o);
            pump(c)?;
            Ok(undefined)
        }
        "createObjectStore" | "deleteObjectStore" => {
            let store = text(arg(a, 0)?, c)?;
            let (_, stores, tx) = db_info(o)?;
            let tx = tx.ok_or_else(|| err("InvalidStateError"))?;
            tx_info(&tx)?;
            let exists = stores.iter().any(|s| s.name == store);
            let create = name == "createObjectStore";
            if create == exists {
                return Err(err(if create {
                    "ConstraintError"
                } else {
                    "NotFoundError"
                }));
            }
            let kp = option(a.get(1), "keyPath", c)?;
            let spec = StoreSpec {
                name: store.clone(),
                auto: option(a.get(1), "autoIncrement", c)?.to_boolean(),
                key_path: if kp.is_null_or_undefined() {
                    None
                } else {
                    Some(path(&kp, c)?)
                },
                indexes: vec![],
            };
            if let Kind::Db { stores, .. } = &mut *state(o)?.borrow_mut() {
                stores.retain(|s| s.name != store);
                if create {
                    stores.push(spec)
                }
            }
            if let Kind::Tx { names, .. } = &mut *state(&tx)?.borrow_mut() {
                names.retain(|s| s != &store);
                if create {
                    names.push(store.clone())
                }
                prop(&tx, "objectStoreNames", strings(names, c), c)?;
            }
            names(o, c)?;
            if create {
                Ok(source(&tx, store, None, c)?.into())
            } else {
                Ok(undefined)
            }
        }
        "transaction" => {
            let (db, stores, upgrade) = db_info(o)?;
            if upgrade.is_some() {
                return Err(err("InvalidStateError"));
            }
            let value = arg(a, 0)?;
            let mut scope = if value.as_object().is_some_and(|v| v.is_array()) {
                platform::sequence(value, c)?
                    .iter()
                    .map(|v| text(v, c))
                    .collect::<JsResult<Vec<_>>>()?
            } else {
                vec![text(value, c)?]
            };
            scope.sort();
            scope.dedup();
            if scope.is_empty() || scope.iter().any(|n| !stores.iter().any(|s| &s.name == n)) {
                return Err(err("NotFoundError"));
            }
            let mode = match a
                .get(1)
                .filter(|v| !v.is_undefined())
                .map(|v| text(v, c))
                .transpose()?
                .as_deref()
            {
                Some("readwrite") => Mode::ReadWrite,
                None | Some("readonly") => Mode::ReadOnly,
                _ => return Err(err("TypeError")),
            };
            let h = host(c)?;
            let ticket = h
                .service
                .begin(
                    h.batch(),
                    &db,
                    &scope.iter().map(String::as_str).collect::<Vec<_>>(),
                    mode,
                )
                .map_err(|_| err("InvalidStateError"))?;
            let tx = transaction(o, scope, mode, c)?;
            let receiver = tx.clone();
            c.enqueue_job(
                NativeAsyncJob::new(async move |realm| {
                    match ticket.wait().await {
                        Ok(t) => {
                            drive(receiver, t, realm).await?;
                        }
                        Err(e) => {
                            cancel(&receiver, &e.to_string(), &mut realm.borrow_mut())?;
                        }
                    }
                    Ok(JsValue::undefined())
                })
                .into(),
            );
            Ok(tx.into())
        }
        "objectStore" => Ok(source(o, text(arg(a, 0)?, c)?, None, c)?.into()),
        "abort" | "commit" => {
            tx_info(o)?;
            if let Kind::Tx { abort, sealed, .. } = &mut *state(o)?.borrow_mut() {
                *abort = name == "abort";
                *sealed = true
            }
            Ok(undefined)
        }
        "continue" | "advance" | "update" | "delete"
            if matches!(*state(o)?.borrow(), Kind::Cursor { .. }) =>
        {
            let (src, q, mut spec) = match &*state(o)?.borrow() {
                Kind::Cursor {
                    source,
                    req,
                    spec,
                    active: true,
                } => (source.clone(), req.clone(), spec.clone()),
                _ => return Err(err("InvalidStateError")),
            };
            let (tx, store, _) = source_info(&src)?;
            let (db, mode, _) = tx_info(&tx)?;
            let (last, pk) = spec.after.clone().ok_or_else(|| err("InvalidStateError"))?;
            if matches!(name, "update" | "delete") {
                if mode == Mode::ReadOnly {
                    return Err(err("ReadOnlyError"));
                }
                let q = request(o.clone().into(), tx.clone().into(), c)?;
                let (action, result) = if name == "delete" {
                    (Action::Delete { store, key: pk }, Output::Void)
                } else {
                    let graph = serialize(arg(a, 0)?, c)?;
                    let spec = db_info(&db)?
                        .1
                        .into_iter()
                        .find(|s| s.name == store)
                        .ok_or_else(|| err("NotFoundError"))?;
                    let key = if let Some(p) = spec.key_path {
                        let k = match p {
                            KeyPath::Single(path) => graph.project(&path),
                            KeyPath::Compound(paths) => paths
                                .iter()
                                .map(|p| graph.project(p))
                                .collect::<Option<Vec<_>>>()
                                .map(Value::Array),
                        };
                        if k.as_ref()
                            .is_none_or(|k| !indexed::compare(k, &pk).is_ok_and(|v| v.is_eq()))
                        {
                            return Err(err("DataError"));
                        }
                        None
                    } else {
                        Some(pk)
                    };
                    (
                        Action::SaveGraph {
                            store,
                            key,
                            graph,
                            add_only: false,
                        },
                        Output::Key,
                    )
                };
                return queue(
                    &tx,
                    Work {
                        request: q,
                        source: o.clone(),
                        action,
                        result,
                    },
                );
            }
            if name == "advance" {
                let n = arg(a, 0)?.to_number(c)?;
                if !(1.0..=u32::MAX as f64).contains(&n) {
                    return Err(err("TypeError"));
                }
                spec.skip = n as usize - 1;
            } else if let Some(v) = a.first().filter(|v| !v.is_undefined()) {
                let k = key(v, c)?;
                let cmp = indexed::compare(&k, &last).map_err(|_| err("DataError"))?;
                if cmp.is_eq() || cmp.is_lt() != spec.reverse {
                    return Err(err("DataError"));
                }
                spec.seek = Some(k);
            }
            if let Kind::Cursor { active, .. } = &mut *state(o)?.borrow_mut() {
                *active = false
            }
            prop(&q, "readyState", string("pending"), c)?;
            cursor_work(&src, q, spec)?;
            Ok(undefined)
        }
        _ => store_method(name, o, a, c),
    }
}
fn store_method(name: &str, o: &JsObject, a: &[JsValue], c: &mut Context) -> JsResult<JsValue> {
    let (tx, store, index) = source_info(o)?;
    let (db, mode, _) = tx_info(&tx)?;
    if matches!(name, "createIndex" | "deleteIndex" | "index") {
        let n = text(arg(a, 0)?, c)?;
        if name != "index" {
            if mode != Mode::VersionChange {
                return Err(err("InvalidStateError"));
            }
            let new = if name == "createIndex" {
                Some(Index {
                    name: n.clone(),
                    path: path(arg(a, 1)?, c)?,
                    unique: option(a.get(2), "unique", c)?.to_boolean(),
                    multi: option(a.get(2), "multiEntry", c)?.to_boolean(),
                })
            } else {
                None
            };
            if let Kind::Db { stores, .. } = &mut *state(&db)?.borrow_mut() {
                let spec = stores
                    .iter_mut()
                    .find(|s| s.name == store)
                    .ok_or_else(|| err("NotFoundError"))?;
                if let Some(idx) = new {
                    if spec.indexes.iter().any(|x| x.name == n) {
                        return Err(err("ConstraintError"));
                    }
                    spec.indexes.push(idx)
                } else {
                    spec.indexes.retain(|i| i.name != n)
                }
                prop(
                    o,
                    "indexNames",
                    strings(
                        &spec
                            .indexes
                            .iter()
                            .map(|s| s.name.clone())
                            .collect::<Vec<_>>(),
                        c,
                    ),
                    c,
                )?;
            }
            if name == "deleteIndex" {
                return Ok(JsValue::undefined());
            }
        }
        return Ok(source(&tx, store, Some(n), c)?.into());
    }
    let q = request(o.clone().into(), tx.clone().into(), c)?;
    let (action, result) = if matches!(name, "put" | "add" | "clear" | "delete") {
        if mode == Mode::ReadOnly {
            return Err(err("ReadOnlyError"));
        }
        match name {
            "clear" => (Action::Clear { store }, Output::Void),
            "delete" => {
                let v = arg(a, 0)?;
                if v.is_null_or_undefined() {
                    return Err(err("DataError"));
                }
                (
                    Action::DeleteRange {
                        store,
                        range: range(Some(v), c)?,
                    },
                    Output::Void,
                )
            }
            _ => {
                let graph = serialize(arg(a, 0)?, c)?;
                let k = a
                    .get(1)
                    .filter(|v| !v.is_undefined())
                    .map(|v| key(v, c))
                    .transpose()?;
                let s = db_info(&db)?
                    .1
                    .into_iter()
                    .find(|s| s.name == store)
                    .ok_or_else(|| err("NotFoundError"))?;
                if !s.auto
                    && let Some(ref path) = s.key_path
                {
                    let valid = match path {
                        KeyPath::Single(p) => graph
                            .project(p)
                            .is_some_and(|v| indexed::compare(&v, &v).is_ok()),
                        KeyPath::Compound(paths) => paths.iter().all(|p| {
                            graph
                                .project(p)
                                .is_some_and(|v| indexed::compare(&v, &v).is_ok())
                        }),
                    };
                    if !valid {
                        return Err(err("DataError"));
                    }
                }
                if s.key_path.is_some() && k.is_some()
                    || s.key_path.is_none() && !s.auto && k.is_none()
                {
                    return Err(err("DataError"));
                }
                (
                    Action::SaveGraph {
                        store,
                        key: k,
                        graph,
                        add_only: name == "add",
                    },
                    Output::Key,
                )
            }
        }
    } else {
        if matches!(name, "get" | "getKey") && arg(a, 0)?.is_null_or_undefined() {
            return Err(err("DataError"));
        }
        let r = range(a.first(), c)?;
        if matches!(name, "openCursor" | "openKeyCursor") {
            let dir = a
                .get(1)
                .filter(|v| !v.is_undefined())
                .map(|v| text(v, c))
                .transpose()?
                .unwrap_or_else(|| "next".into());
            if !matches!(dir.as_str(), "next" | "nextunique" | "prev" | "prevunique") {
                return Err(err("TypeError"));
            }
            return cursor_work(
                o,
                q,
                CursorSpec {
                    range: r,
                    reverse: dir.starts_with("prev"),
                    unique: dir.ends_with("unique"),
                    only_keys: name == "openKeyCursor",
                    after: None,
                    skip: 0,
                    seek: None,
                },
            );
        }
        let (select, result) = match name {
            "get" => (Select::First, Output::Record),
            "getKey" => (Select::FirstKey, Output::Key),
            "getAllKeys" => (Select::Keys, Output::Keys),
            "getAll" => (Select::Values, Output::Records),
            "count" => (Select::Count, Output::Key),
            _ => return Err(err("InvalidStateError")),
        };
        let limit = a
            .get(1)
            .and_then(JsValue::as_number)
            .filter(|n| *n > 0.0)
            .map(|n| n as usize);
        (
            Action::Query {
                store,
                index,
                range: r,
                reverse: false,
                unique: false,
                offset: 0,
                limit,
                select,
            },
            result,
        )
    };
    queue(
        &tx,
        Work {
            request: q,
            source: o.clone(),
            action,
            result,
        },
    )
}

fn cancel(tx: &JsObject, name: &str, c: &mut Context) -> JsResult<()> {
    let (db, pending) = match &mut *state(tx)?.borrow_mut() {
        Kind::Tx {
            db,
            queue,
            finished,
            ..
        } => {
            *finished = true;
            (db.clone(), std::mem::take(queue))
        }
        _ => return Err(err("InvalidStateError")),
    };
    if name != "AbortError" {
        prop(tx, "error", error_obj(name, c)?, c)?
    }
    for w in pending {
        let _ = failure(&[&w.request, tx, &db], "AbortError", c);
    }
    let _ = event(&[tx, &db], "abort", None, c);
    Ok(())
}
async fn drive(tx: JsObject, mut worker: Transaction, realm: &Realm<'_>) -> JsResult<bool> {
    let s = state(&tx)?;
    loop {
        let (db, work, aborted) = match &mut *s.borrow_mut() {
            Kind::Tx {
                db, abort, queue, ..
            } => (
                db.clone(),
                if *abort { None } else { queue.pop_front() },
                *abort,
            ),
            _ => return Err(err("InvalidStateError")),
        };
        if aborted {
            let _ = worker.abort().await;
            cancel(&tx, "AbortError", &mut realm.borrow_mut())?;
            return Ok(false);
        }
        let Some(w) = work else { break };
        let value = worker.request_with_savepoint(w.action.clone()).await;
        let error = {
            let c = &mut realm.borrow_mut();
            match value {
                Ok(v) => read_result(&w, &v, c)
                    .and_then(|x| finish(&w.request, x, c))
                    .err()
                    .map(|_| "AbortError".to_owned()),
                Err(e) => {
                    let name = e.to_string();
                    if failure(&[&w.request, &tx, &db], &name, c).unwrap_or(false) {
                        None
                    } else {
                        Some(name)
                    }
                }
            }
        };
        // Let Promise reactions submitted by a request handler enqueue follow-up work.
        let (notify, wait) = futures_channel::oneshot::channel();
        realm.borrow_mut().enqueue_job(
            boa_engine::job::PromiseJob::new(move |_| {
                let _ = notify.send(());
                Ok(JsValue::undefined())
            })
            .into(),
        );
        let _ = wait.await;
        if let Some(name) = error {
            let _ = worker.abort().await;
            cancel(&tx, &name, &mut realm.borrow_mut())?;
            return Ok(false);
        }
    }
    if let Kind::Tx { finished, .. } = &mut *s.borrow_mut() {
        *finished = true
    }
    match worker.commit().await {
        Ok(()) => {
            let _ = event(&[&tx], "complete", None, &mut realm.borrow_mut());
            Ok(true)
        }
        Err(e) => {
            cancel(&tx, &e.to_string(), &mut realm.borrow_mut())?;
            Ok(false)
        }
    }
}
fn pump(c: &mut Context) -> JsResult<()> {
    let h = host(c)?;
    if h.busy.get() || h.opens.borrow().is_empty() {
        return Ok(());
    }
    h.busy.set(true);
    c.enqueue_job(
        NativeAsyncJob::new(async move |realm| {
            let order = host(&realm.borrow())?
                .opens
                .borrow_mut()
                .pop_front()
                .ok_or_else(|| err("InvalidStateError"))?;
            let result = open(order, realm).await;
            let c = &mut realm.borrow_mut();
            host(c)?.busy.set(false);
            if !result? {
                pump(c)?
            }
            Ok(JsValue::undefined())
        })
        .into(),
    );
    Ok(())
}
async fn open(mut order: Open, realm: &Realm<'_>) -> JsResult<bool> {
    let ticket = {
        let c = realm.borrow();
        let h = host(&c)?;
        h.service
            .begin(h.batch(), &order.name, &[], Mode::VersionChange)
            .map_err(|_| err("InvalidStateError"))?
    };
    let mut worker = ticket.wait().await.map_err(|_| err("InvalidStateError"))?;
    let old = match worker.request_with_savepoint(Action::Schema).await {
        Ok(v) => v,
        Err(Error::Missing) => json!({"version":0,"stores":[]}),
        Err(e) => {
            failure(&[&order.request], &e.to_string(), &mut realm.borrow_mut())?;
            return Ok(false);
        }
    };
    let previous = old["version"].as_u64().ok_or_else(|| err("DataError"))?;
    let stores: Vec<StoreSpec> =
        serde_json::from_value(old["stores"].clone()).map_err(|_| err("DataError"))?;
    let version = order.version.unwrap_or(previous.max(1));
    if !order.delete && version < previous {
        worker.abort().await.map_err(|_| err("AbortError"))?;
        failure(&[&order.request], "VersionError", &mut realm.borrow_mut())?;
        return Ok(false);
    }
    if order.delete || previous < version {
        let blocked = {
            let c = &mut realm.borrow_mut();
            let live = host(c)?.live.borrow().clone();
            let interested = |o: &JsObject| db_info(o).is_ok_and(|(n, _, _)| n == order.name);
            let versions = Some((previous, (!order.delete).then_some(version)));
            if !order.notified {
                for db in live.iter().filter(|o| interested(o)) {
                    let _ = event(&[db], "versionchange", versions, c);
                }
                if live.iter().any(interested) {
                    let _ = event(&[&order.request], "blocked", versions, c);
                }
                order.notified = true;
            }
            live.iter().any(interested)
        };
        if blocked {
            worker.abort().await.map_err(|_| err("AbortError"))?;
            let h = realm.borrow();
            let host = host(&h)?;
            host.opens.borrow_mut().push_front(order);
            return Ok(true);
        }
    }
    let q = order.request;
    if order.delete {
        worker
            .request(Action::DeleteDb)
            .await
            .map_err(|_| err("AbortError"))?;
        worker.commit().await.map_err(|_| err("AbortError"))?;
        finish(&q, JsValue::undefined(), &mut realm.borrow_mut())?;
        return Ok(false);
    }
    let db = {
        let c = &mut realm.borrow_mut();
        let o = obj(
            Kind::Db {
                name: order.name.clone(),
                stores: stores.clone(),
                version,
                closed: false,
                upgrade: None,
            },
            &[
                "transaction",
                "createObjectStore",
                "deleteObjectStore",
                "close",
            ],
            c,
        )?;
        prop(&o, "name", string(&order.name), c)?;
        prop(&o, "version", version as f64, c)?;
        names(&o, c)?;
        o
    };
    if previous < version {
        let tx = {
            let c = &mut realm.borrow_mut();
            let tx = transaction(
                &db,
                stores.iter().map(|x| x.name.clone()).collect(),
                Mode::VersionChange,
                c,
            )?;
            if let Kind::Db { upgrade, .. } = &mut *state(&db)?.borrow_mut() {
                *upgrade = Some(tx.clone())
            }
            prop(&q, "transaction", tx.clone(), c)?;
            prop(&q, "result", db.clone(), c)?;
            prop(&q, "readyState", string("done"), c)?;
            if event(&[&q], "upgradeneeded", Some((previous, Some(version))), c).is_err()
                && let Kind::Tx { abort, .. } = &mut *state(&tx)?.borrow_mut()
            {
                *abort = true
            }
            tx
        };
        let next = match &mut *state(&db)?.borrow_mut() {
            Kind::Db {
                upgrade, stores, ..
            } => {
                *upgrade = None;
                stores.clone()
            }
            _ => return Err(err("InvalidStateError")),
        };
        let drop_stores = stores
            .into_iter()
            .map(|s| s.name)
            .filter(|n| !next.iter().any(|s| &s.name == n))
            .collect();
        let ok = match worker
            .request(Action::Upgrade {
                version,
                stores: next,
                drop_stores,
            })
            .await
        {
            Ok(_) => drive(tx, worker, realm).await?,
            Err(e) => {
                cancel(&tx, &e.to_string(), &mut realm.borrow_mut())?;
                false
            }
        };
        prop(&q, "transaction", JsValue::null(), &mut realm.borrow_mut())?;
        if !ok {
            if let Kind::Db { closed, .. } = &mut *state(&db)?.borrow_mut() {
                *closed = true
            }
            failure(&[&q], "AbortError", &mut realm.borrow_mut())?;
            return Ok(false);
        }
    } else {
        worker.commit().await.map_err(|_| err("AbortError"))?;
    }
    let c = &mut realm.borrow_mut();
    if db_info(&db).is_ok() {
        host(c)?.live.borrow_mut().push(db.clone())
    }
    finish(&q, db.into(), c)?;
    Ok(false)
}
/// Bind the factory to a single origin and dedicated document context.
pub fn install(c: &mut Context, service: Scheduler, scope: Batch) -> JsResult<()> {
    if c.has_data::<Host>() || !scope.ops.is_empty() {
        return Err(err("InvalidStateError"));
    }
    crate::Context::new(&scope, crate::now()).map_err(|_| err("SecurityError"))?;
    let factory = obj(
        Kind::Plain,
        &["open", "deleteDatabase", "cmp", "databases"],
        c,
    )?;
    let range = obj(
        Kind::Plain,
        &["only", "bound", "lowerBound", "upperBound"],
        c,
    )?;
    c.insert_data(Host {
        service,
        scope,
        live: RefCell::default(),
        opens: RefCell::default(),
        busy: std::cell::Cell::new(false),
    });
    c.register_global_property(js_string!("indexedDB"), factory, Attribute::CONFIGURABLE)?;
    c.register_global_property(js_string!("IDBKeyRange"), range, Attribute::CONFIGURABLE)?;
    Ok(())
}
