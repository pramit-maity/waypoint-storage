#![forbid(unsafe_code)]
use boa_engine::{Context, Source};
use futures_executor::block_on;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use waypoint_storage::{
    Batch, Error, Op, Storage,
    external::{
        Access::{Read, ReadWrite as Writable},
        Broker,
        Permission::*,
    },
    indexed::Action,
    scheduler::{Mode::*, Scheduler},
    structured,
};
fn scope() -> Batch {
    Batch::new("https://shop.example.org/", vec![])
}
fn act(v: Value) -> Action {
    serde_json::from_value(v).unwrap()
}
fn setup(mut s: Storage) -> Scheduler {
    let mut b = scope();
    b.ops.push(Op::Db {
        name: "shop".into(),
        action: act(json!({"upgrade":{"version":1,"stores":[{"name":"items"},{"name":"other"}]}})),
    });
    s.apply(b).unwrap();
    Scheduler::new(s).unwrap()
}
fn service() -> Scheduler {
    setup(Storage::private().unwrap())
}
fn put(store: &str, n: u32) -> Action {
    act(json!({"put":{"store":store,"key":n,"value":n,"add_only":true}}))
}
fn count(store: &str) -> Action {
    Action::Count {
        store: store.into(),
    }
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("waypoint-{:x}", getrandom::u64().unwrap()));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn run_js(s: Scheduler, script: &str) {
    let mut c = Context::default();
    structured::install(&mut c).unwrap();
    structured::async_store::bind(&mut c, s.clone(), scope(), "shop", "items").unwrap();
    c.eval(Source::from_bytes(script)).unwrap();
    assert!(!c.eval(Source::from_bytes("done")).unwrap().to_boolean());
    c.run_jobs().unwrap();
    assert!(c.eval(Source::from_bytes("done")).unwrap().to_boolean());
    drop(c);
    block_on(s.shutdown()).unwrap();
}
#[test]
fn js_promises_snapshot_and_reopen_in_new_realm() {
    let tmp = Temp::new();
    let path = tmp.0.join("test.store");
    let open = || Storage::open(&path, b"scratch test only!").unwrap();
    run_js(
        setup(open()),
        r#"
 let done=false;
 (async()=>{let a={key:7n};a.self=a;a.binary=new Uint8Array([7,8,9]);a.map=new Map([[a,a.binary]]);a.file=new File(['hello'],'x',{lastModified:1});
 const p=waypointPut(1,a);a.binary.fill(0);await p;
 const b=await waypointGet(1);done=b.binary[1]===8&&b!==a;})();"#,
    );
    run_js(
        Scheduler::new(open()).unwrap(),
        r#"
 let done=false;
 (async()=>{let v=await waypointGet(1);const content=await v.file.text();
 await waypointDelete(1);const gone=await waypointGet(1);
 done=v.self===v&&v.key===7n&&v.map.get(v)===v.binary&&v.binary[1]===8&&content==='hello'&&gone===undefined})();"#,
    )
}
#[test]
fn native_cloning() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_waypoint-storage"))
        .arg("--check-v3")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["passed"], 43);
}
#[test]
fn shared_readers_and_fair_writer() {
    block_on(async {
        let s = service();
        let begin = |mode| s.begin(scope(), "shop", &["items"], mode).unwrap();
        let a = begin(ReadOnly).wait().await.unwrap();
        let b = begin(ReadOnly).wait().await.unwrap();
        let mut w = begin(ReadWrite);
        w.blocked().await.unwrap();
        let mut r = begin(ReadOnly);
        r.blocked().await.unwrap();
        a.commit().await.unwrap();
        b.commit().await.unwrap();
        let mut x = w.wait().await.unwrap();
        x.request(put("items", 1)).await.unwrap();
        assert_eq!(x.request(count("items")).await.unwrap(), 1);
        x.commit().await.unwrap();
        let mut reader = r.wait().await.unwrap();
        assert_eq!(reader.request(count("items")).await.unwrap(), 1);
        reader.commit().await.unwrap();
        s.shutdown().await.unwrap();
    })
}
#[test]
fn disjoint_writers_preserve_both_commits() {
    block_on(async {
        let s = service();
        let mut a = s
            .begin(scope(), "shop", &["items"], ReadWrite)
            .unwrap()
            .wait()
            .await
            .unwrap();
        let mut b = s
            .begin(scope(), "shop", &["other"], ReadWrite)
            .unwrap()
            .wait()
            .await
            .unwrap();
        a.request(put("items", 1)).await.unwrap();
        b.request(put("other", 2)).await.unwrap();
        b.commit().await.unwrap();
        a.commit().await.unwrap();
        let mut r = s
            .begin(scope(), "shop", &["items", "other"], ReadOnly)
            .unwrap()
            .wait()
            .await
            .unwrap();
        for store in ["items", "other"] {
            assert_eq!(r.request(count(store)).await.unwrap(), 1);
        }
    })
}
#[test]
fn abort_cancel_and_constraint_failure_rollback() {
    block_on(async {
        let s = service();
        let start = || s.begin(scope(), "shop", &["items"], ReadWrite).unwrap();
        let mut x = start().wait().await.unwrap();
        x.request(put("items", 1)).await.unwrap();
        let mut canceled = start();
        canceled.blocked().await.unwrap();
        drop(canceled);
        assert!(matches!(
            x.request(put("items", 1)).await,
            Err(Error::Constraint)
        ));
        assert!(x.commit().await.is_err());
        let mut y = start().wait().await.unwrap();
        assert_eq!(y.request(count("items")).await.unwrap(), 0);
        y.request(put("items", 1)).await.unwrap();
        y.abort().await.unwrap();
        let mut z = start().wait().await.unwrap();
        z.request(put("items", 1)).await.unwrap();
        drop(z);
        let mut r = start().wait().await.unwrap();
        assert_eq!(r.request(count("items")).await.unwrap(), 0);
    })
}
#[test]
fn upgrade_waits_for_connection_and_transaction() {
    block_on(async {
        let s = service();
        let mut conn = s.connect(scope(), "shop").unwrap().wait().await.unwrap();
        let reader = s
            .begin(scope(), "shop", &["items"], ReadOnly)
            .unwrap()
            .wait()
            .await
            .unwrap();
        let mut up = s.begin(scope(), "shop", &[], VersionChange).unwrap();
        up.blocked().await.unwrap();
        conn.version_change().await.unwrap();
        drop(conn);
        reader.commit().await.unwrap();
        let mut upgrade = up.wait().await.unwrap();
        assert_eq!(
            upgrade
                .request(act(
                    json!({"upgrade":{"version":2,"stores":[{"name":"new"}]}})
                ))
                .await
                .unwrap(),
            2
        );
        upgrade.commit().await.unwrap();
        s.begin(scope(), "shop", &["new"], ReadOnly)
            .unwrap()
            .wait()
            .await
            .unwrap()
            .commit()
            .await
            .unwrap();
    })
}
#[test]
fn scope_errors_and_partition_isolation() {
    block_on(async {
        let s = service();
        let mut reader = s
            .begin(scope(), "shop", &["items"], ReadOnly)
            .unwrap()
            .wait()
            .await
            .unwrap();
        assert!(s.shutdown().await.is_err());
        assert!(matches!(
            reader.request(put("items", 1)).await,
            Err(Error::ReadOnly)
        ));
        let mut tx = s
            .begin(scope(), "shop", &["items"], ReadWrite)
            .unwrap()
            .wait()
            .await
            .unwrap();
        assert!(matches!(
            tx.request(count("other")).await,
            Err(Error::Missing)
        ));
        let mut third = scope();
        third.top = Some("https://elsewhere.test/".into());
        assert!(matches!(
            s.begin(third, "shop", &["items"], ReadOnly)
                .unwrap()
                .wait()
                .await,
            Err(Error::Missing)
        ));
    })
}
#[test]
fn require_activation_and_same_origin() {
    let tmp = Temp::new();
    let mut b = Broker::default();
    assert!(b.grant_folder(&scope(), &tmp.0, Read, false).is_err());
    let mut sc = scope();
    sc.top = Some("https://other.example.org".into());
    assert!(b.grant_folder(&sc, &tmp.0, Read, true).is_err());
    assert!(
        b.grant_folder(
            &Batch::new("http://unsafe.example", vec![]),
            &tmp.0,
            Read,
            true
        )
        .is_err()
    );
}
#[test]
fn external_grant_lifetime() {
    let tmp = Temp::new();
    let p = tmp.0.join("chosen");
    fs::write(&p, b"abcdef").unwrap();
    let mut b = Broker::default();
    let h = b.grant_file(&scope(), &p, Read, true).unwrap();
    assert_eq!(b.query(&scope(), h, Writable), Prompt);
    assert!(b.write(&scope(), h, &[], b"no").is_err());
    assert_eq!(b.read(&scope(), h, &[]).unwrap(), b"abcdef");
    let mut other = scope();
    other.tab = 9;
    assert_eq!(b.query(&other, h, Read), Denied);
    assert_eq!(
        b.query(&Batch::new("https://other.test/", vec![]), h, Read),
        Denied
    );
    assert!(b.revoke(h));
    assert_eq!(b.query(&scope(), h, Read), Denied);
    let rw = b.grant_file(&scope(), &p, Writable, true).unwrap();
    b.write(&scope(), rw, &[], b"ok").unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"ok");
    b.close_tab(scope().tab);
    assert_eq!(b.query(&scope(), rw, Read), Denied);
}
#[test]
fn directory_grants_create_and_confine() {
    let tmp = Temp::new();
    fs::create_dir(tmp.0.join("folder")).unwrap();
    let mut b = Broker::default();
    let h = b.grant_folder(&scope(), &tmp.0, Writable, true).unwrap();
    for bad in [
        "..", ".", "a/../b", "a\\b", "C:aux", "COM1.txt", "CON", "x:alt", "test.", "tmp ",
    ] {
        assert!(b.write(&scope(), h, &[bad], b"x").is_err());
    }
    let child = ["folder", "ok"];
    b.write(&scope(), h, &child, b"abc").unwrap();
    assert!(b.write(&scope(), h, &child, b"replace").is_err());
    assert_eq!(b.read(&scope(), h, &child).unwrap(), b"abc");
}
#[cfg(unix)]
#[test]
fn reject_links() {
    use std::os::unix::fs::symlink;
    let tmp = Temp::new();
    let child = tmp.0.join("folder");
    fs::create_dir(&child).unwrap();
    let outside = tmp.0.join("other");
    fs::write(&outside, b"x").unwrap();
    symlink(&outside, child.join("link")).unwrap();
    symlink(&tmp.0, child.join("up")).unwrap();
    fs::hard_link(&outside, child.join("hard")).unwrap();
    let mut b = Broker::default();
    let h = b.grant_folder(&scope(), &child, Writable, true).unwrap();
    assert!(b.read(&scope(), h, &["link"]).is_err());
    assert!(b.read(&scope(), h, &["hard"]).is_err());
    assert!(b.read(&scope(), h, &["up", "other"]).is_err());
    assert!(b.write(&scope(), h, &["up", "new"], b"x").is_err());
}
