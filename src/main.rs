#![forbid(unsafe_code)]
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    process::ExitCode,
};
use waypoint_storage::{Batch, MIB, Storage};
type Any<T> = Result<T, Box<dyn std::error::Error>>;
const HELP: &str = "Waypoint Storage 0.5.0
  --self-test        verify this executable and storage across processes
  --demo             test a temporary profile across a restart
  --check-v4         run asynchronous web API checks in Boa
  --check-v3         run structuredClone checks in Boa
  --pick-file        Windows file selection, read only, print size
  --check            check bundled storage cases and print JSON
  --private          process JSON lines in memory
  --profile FILE     open an encrypted profile with a hidden prompt\n  --profile FILE --password-stdin   read the passphrase from the first input line\n  --migrate OLD NEW  copy a v1 profile to a fresh encrypted file
  --version          show the version
Give the broker only trusted host input. See README.md for examples.";
#[derive(Deserialize)]
#[serde(tag = "admin", rename_all = "snake_case", deny_unknown_fields)]
enum Admin {
    Inventory,
    ClearSite { top: String },
    ClearAll,
    CloseTab { tab: u64 },
    CloneTab { from: u64, to: u64 },
}
fn dispatch(s: &mut Storage, line: &[u8]) -> Any<Value> {
    let v: Value = serde_json::from_slice(line)?;
    if v.get("admin").is_some() {
        match serde_json::from_value(v)? {
            Admin::Inventory => return Ok(json!(s.inventory())),
            Admin::ClearSite { top } => s.clear(Some(&top))?,
            Admin::ClearAll => s.clear(None)?,
            Admin::CloseTab { tab } => s.close_tab(tab),
            Admin::CloneTab { from, to } => s.clone_tab(from, to)?,
        }
        Ok(json!({"ok":true}))
    } else {
        Ok(serde_json::to_value(s.apply(serde_json::from_value(v)?)?)?)
    }
}
fn serve(mut s: Storage) -> Any<bool> {
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut ok = true;
    loop {
        let mut line = vec![];
        let mut over = false;
        loop {
            let buf = input.fill_buf()?;
            if buf.is_empty() {
                break;
            }
            let end = buf.iter().position(|b| *b == b'\n');
            let n = end.map_or(buf.len(), |i| i + 1);
            if line.len() + n > 32 * MIB {
                over = true
            } else if !over {
                line.extend_from_slice(&buf[..n])
            }
            input.consume(n);
            if end.is_some() {
                break;
            }
        }
        if line.is_empty() && !over {
            break;
        }
        let line = line.strip_prefix(&[239, 187, 191]).unwrap_or(&line);
        if !over && line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let result = if over {
            Err("QuotaExceededError".into())
        } else {
            dispatch(&mut s, line)
        };
        let reply = result.unwrap_or_else(|e| {
            ok = false;
            json!({"error":e.to_string()})
        });
        serde_json::to_writer(&mut out, &reply)?;
        writeln!(out)?;
        out.flush()?;
    }
    Ok(ok)
}
fn demo() -> Any<bool> {
    let dir = env::temp_dir().join(format!(
        "waypoint-storage-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    let p = dir.join("demo.redb");
    let result = (|| -> Any<bool> {
        let mut key = zeroize::Zeroizing::new([0; 32]);
        getrandom::fill(&mut *key).map_err(|_| "random generator unavailable")?;
        let mut s = Storage::open(&p, &*key)?;
        let run = |s: &mut Storage, host: &str, ops: Value| -> Any<Vec<Value>> {
            Ok(s.apply(Batch::new(host, serde_json::from_value(ops)?))?
                .results)
        };
        let site = "https://shop.example/cart";
        run(
            &mut s,
            site,
            json!([
            {"op":"local","action":{"set":["theme","midnight"]}},
            {"op":"session","action":{"set":["cart","tea"]}},
            {"op":"cookie_set","line":"language=bn; Max-Age=3600; Secure; Path=/"},
            {"op":"cookie_set","line":"visit=yes; HttpOnly; Secure"},
            {"op":"db","name":"shop","action":{"upgrade":{"version":1,"stores":[{"name":"orders","auto":true}]}}},
            {"op":"db","name":"shop","action":{"put":{"store":"orders","value":{"item":"Tea","price":20}}}},
            {"op":"cache","action":{"put":{"name":"offline","request":{"url":"/menu"},"response":{"body":"Tea menu"}}}}
            ]),
        )?;
        let read = json!([{"op":"local","action":{"get":"theme"}},{"op":"session","action":{"get":"cart"}},{"op":"cookies"}]);
        let before = run(&mut s, site, read.clone())?;
        let other = run(&mut s, "https://other.example/", read.clone())?;
        drop(s);
        let mut s = Storage::open(&p, &*key)?;
        let after = run(&mut s, site, read)?;
        let durable = run(
            &mut s,
            site,
            json!([
            {"op":"db","name":"shop","action":{"get":{"store":"orders","key":1}}},
            {"op":"cache","action":{"match":{"name":"offline","request":{"url":"/menu"}}}}
            ]),
        )?;
        let checks = [
            (
                "Same session",
                json!(before) == json!(["midnight", "tea", "language=bn; visit=yes"]),
            ),
            (
                "Unrelated origin sees no data",
                json!(other) == json!([null, null, ""]),
            ),
            (
                "Restart keeps theme and persistent cookie only",
                json!(after) == json!(["midnight", null, "language=bn"]),
            ),
            (
                "Order and cached menu survive restart",
                durable[0]["price"] == 20 && durable[1]["body"] == "Tea menu",
            ),
        ];
        println!("Waypoint Storage | disposable profile");
        for (label, ok) in checks {
            println!("{}  {label}", if ok { "PASS" } else { "FAIL" })
        }
        Ok(checks.iter().all(|x| x.1))
    })();
    if p.exists() {
        fs::remove_file(&p)?;
    }
    fs::remove_dir(dir)?;
    result
}
fn check() -> Any<bool> {
    let mut s = Storage::private()?;
    let mut suite: Vec<Value> = serde_json::from_str(include_str!("../tests/cases.json"))?;
    suite.extend(serde_json::from_str::<Vec<Value>>(include_str!(
        "../tests/extended.json"
    ))?);
    let mut results = vec![];
    let mut passed = 0;
    for case in &suite {
        let ops = serde_json::from_value(case["ops"].clone())?;
        let req = Batch::new("http://127.0.0.1:7712/suite.html", ops);
        let actual = match s.apply(req) {
            Ok(reply) => {
                let last = reply.results.last().ok_or("case has no result")?;
                if let Some(path) = case.get("pointer").and_then(Value::as_str) {
                    last.pointer(path).ok_or("invalid result pointer")?.clone()
                } else {
                    last.clone()
                }
            }
            Err(e) => json!({"error":e.to_string()}),
        };
        let pass = actual == case["expected"];
        if pass {
            passed += 1
        }
        results.push(json!({"name":case["name"],"area":case["area"],"result":actual,"pass":pass}));
    }
    println!(
        "{}",
        json!({"total":suite.len(),"passed":passed,"cases":results})
    );
    Ok(passed == suite.len() && passed > 0)
}
fn password(piped: bool, confirm: bool) -> Any<zeroize::Zeroizing<String>> {
    if piped {
        let mut line = zeroize::Zeroizing::new(String::new());
        io::stdin().read_line(&mut line)?;
        while line.ends_with(['\r', '\n']) {
            line.pop();
        }
        return Ok(line);
    }
    let secret = zeroize::Zeroizing::new(rpassword::prompt_password(
        "Profile passphrase (12+ bytes): ",
    )?);
    if confirm {
        let second =
            zeroize::Zeroizing::new(rpassword::prompt_password("Confirm new passphrase: ")?);
        if second != secret {
            return Err("Passphrases do not match".into());
        }
    }
    Ok(secret)
}
/// Portable smoke checks for the actual executable and its host OS. Never
/// read the user's profile. Generate and discard a secret and a private path.
fn self_test() -> Any<bool> {
    use base64::Engine;
    use std::process::{Command, Stdio};
    use zeroize::Zeroizing;
    let exe = env::current_exe()?;
    let dir = env::temp_dir().join(format!(
        "Waypoint-চা-{:016x}",
        getrandom::u64().map_err(|_| "randomness unavailable")?
    ));
    fs::create_dir(&dir)?;
    let path = dir.join("test profile.redb");
    let result = (|| -> Any<bool> {
        let mut random = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *random).map_err(|_| "randomness unavailable")?;
        let pass =
            Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(random.as_slice()));
        let drive = |key: &str, commands: &str| -> Any<std::process::Output> {
            let mut child = Command::new(&exe)
                .arg("--profile")
                .arg(&path)
                .arg("--password-stdin")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            {
                let mut input = child.stdin.take().ok_or("no input pipe")?;
                writeln!(input, "{key}")?;
                input.write_all(commands.as_bytes())?;
            }
            Ok(child.wait_with_output()?)
        };
        let written = drive(&pass, include_str!("../examples/write.jsonl"))?;
        if !written.status.success() {
            return Err(format!(
                "profile write failed: {}",
                String::from_utf8_lossy(&written.stderr)
            )
            .into());
        }
        let wrong = drive("intentionally wrong key", "")?;
        let reopened = drive(&pass, include_str!("../examples/read.jsonl"))?;
        if !reopened.status.success() {
            return Err(format!(
                "profile reopen failed: {}",
                String::from_utf8_lossy(&reopened.stderr)
            )
            .into());
        }
        let rows = String::from_utf8(reopened.stdout)?
            .lines()
            .map(serde_json::from_str::<Value>)
            .collect::<Result<Vec<_>, _>>()?;
        let raw = fs::read(&path)?;
        let engine = Command::new(&exe).arg("--check").output()?;
        let report: Value = serde_json::from_slice(&engine.stdout)?;
        let web4 = Command::new(&exe).arg("--check-v4").output()?;
        let w: Value = serde_json::from_slice(&web4.stdout)?;
        let clones = Command::new(&exe).arg("--check-v3").output()?;
        let probe: Value = serde_json::from_slice(&clones.stdout)?;
        let checks = [
            (
                "Encrypted profile across processes",
                rows.len() == 3
                    && rows[0]["results"][0] == "night"
                    && rows[0]["results"][2] == "lang=bn"
                    && rows[0]["results"][4]["body"] == "Tea INR 20",
            ),
            (
                "No tab state after restart",
                rows[0]["results"][1].is_null(),
            ),
            (
                "Origin isolation",
                rows[1]["results"] == json!([null, null, "", null, null]),
            ),
            (
                "Wrong passphrase rejected",
                !wrong.status.success()
                    && String::from_utf8_lossy(&wrong.stderr).contains("authenticate"),
            ),
            (
                "No plaintext test markers",
                ["tea.example", "Tea INR 20", pass.as_str()]
                    .iter()
                    .all(|x| !raw.windows(x.len()).any(|w| w == x.as_bytes())),
            ),
            (
                "Message ports, browser values and IndexedDB events",
                web4.status.success() && w["total"] == 38 && w["passed"] == w["total"],
            ),
            (
                "Native structured cloning",
                clones.status.success()
                    && probe["passed"] == probe["total"]
                    && probe["total"] == 43,
            ),
            (
                "Scheduled transactions and cancellation",
                futures_executor::block_on(schedule_probe())?,
            ),
            (
                "External permission scope and revocation",
                grant_probe(&dir)?,
            ),
            ("Byte range served from cache", cache_probe()?),
            (
                "Encrypted permission recovery and withdrawal",
                permission_probe(&dir, &path, pass.as_bytes())?,
            ),
            (
                "Bundled behavioral checks",
                engine.status.success()
                    && report["passed"] == report["total"]
                    && report["total"] == 127,
            ),
        ];
        println!(
            "Waypoint Storage {} | {} {}",
            env!("CARGO_PKG_VERSION"),
            env::consts::OS,
            env::consts::ARCH
        );
        for (name, ok) in checks {
            println!("{}  {name}", if ok { "PASS" } else { "FAIL" })
        }
        println!(
            "{} / {} stored comparison cases",
            report["passed"], report["total"]
        );
        Ok(checks.iter().all(|v| v.1))
    })();
    if path.exists() {
        fs::remove_file(&path)?;
    }
    fs::remove_dir(dir)?;
    result
}

fn run() -> Any<bool> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [] => demo(),
        [a] if a == "--self-test" => self_test(),
        [a] if a == "--demo" => demo(),
        [a] if a == "--check-v4" => check_v4(),
        [a] if a == "--check-v3" => check_v3(),
        #[cfg(windows)]
        [a] if a == "--pick-file" => {
            use waypoint_storage::external::{Access, Broker};
            let mut broker = Broker::default();
            let scope = Batch::new("https://demo.invalid", vec![]);
            let h = broker.pick(&scope, false, Access::Read, true)?;
            println!("Read {} bytes", broker.read(&scope, h, &[])?.len());
            Ok(broker.revoke(h))
        }
        [a] if a == "--check" => check(),
        [a] if a == "--version" => {
            println!("Waypoint Storage {}", env!("CARGO_PKG_VERSION"));
            Ok(true)
        }
        [a] if a == "--help" || a == "-h" => {
            println!("{HELP}");
            Ok(true)
        }
        [a] if a == "--private" => serve(Storage::private()?),
        [a, p, rest @ ..]
            if a == "--profile" && (rest.is_empty() || rest == ["--password-stdin"]) =>
        {
            let pass = password(!rest.is_empty(), !std::path::Path::new(p).exists())?;
            let s = Storage::open(p, pass.as_bytes())?;
            drop(pass);
            serve(s)
        }
        [a, old, new, rest @ ..]
            if a == "--migrate" && (rest.is_empty() || rest == ["--password-stdin"]) =>
        {
            let pass = password(!rest.is_empty(), true)?;
            Storage::migrate_v1(old, new, pass.as_bytes())?;
            println!("Encrypted copy created. The original file is unchanged.");
            Ok(true)
        }
        _ => Err(HELP.into()),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("waypoint-storage: {e}");
            ExitCode::FAILURE
        }
    }
}

fn check_v3() -> Any<bool> {
    use boa_engine::{Context, Source};
    let suite: Vec<Value> = serde_json::from_str(include_str!("../tests/clone.json"))?;
    let mut out = vec![];
    for t in suite {
        let script = format!("(()=>{{ {} }})()", t["js"].as_str().unwrap());
        let mut realm = Context::default();
        let result = match waypoint_storage::structured::install(&mut realm)
            .and_then(|_| realm.eval(Source::from_bytes(script.as_bytes())))
        {
            Ok(v) => json!(v.as_boolean()),
            Err(e) => json!({"error":e.to_string()}),
        };
        out.push(json!({"area":"clone","name":t["name"],"result":result}));
    }
    let passed = out.iter().filter(|t| t["result"] == true).count();
    println!("{}", json!({"passed":passed,"total":out.len(),"cases":out}));
    Ok(passed == out.len())
}

fn scratch() -> Batch {
    Batch::new("https://demo.invalid/", vec![])
}
async fn schedule_probe() -> Any<bool> {
    use waypoint_storage::{
        indexed::Action,
        scheduler::{Mode, Scheduler},
    };
    let service = Scheduler::new(Storage::private()?)?;
    let mut tx = service
        .begin(scratch(), "db", &[], Mode::VersionChange)?
        .wait()
        .await?;
    tx.request(serde_json::from_value(
        json!({"upgrade":{"version":1,"stores":[{"name":"s"}]}}),
    )?)
    .await?;
    tx.commit().await?;
    let mut w = service
        .begin(scratch(), "db", &["s"], Mode::ReadWrite)?
        .wait()
        .await?;
    let mut r = service.begin(scratch(), "db", &["s"], Mode::ReadOnly)?;
    r.blocked().await?;
    w.request(Action::Put {
        store: "s".into(),
        key: Some(json!(1)),
        value: json!("temporary"),
        add_only: true,
    })
    .await?;
    w.abort().await?;
    let mut reader = r.wait().await?;
    let empty = reader.request(Action::Count { store: "s".into() }).await? == 0;
    reader.commit().await?;
    service.shutdown().await?;
    Ok(empty)
}
fn grant_probe(dir: &std::path::Path) -> Any<bool> {
    use waypoint_storage::external::{Access, Broker};
    let mut b = Broker::default();
    let h = b.grant_folder(&scratch(), dir, Access::ReadWrite, true)?;
    let name = "grant.bin";
    b.write(&scratch(), h, &[name], b"test")?;
    let data = b.read(&scratch(), h, &[name]);
    let revoked = b.revoke(h) && b.read(&scratch(), h, &[name]).is_err();
    fs::remove_file(dir.join(name))?;
    Ok(data? == b"test" && revoked)
}
fn cache_probe() -> Any<bool> {
    let batch = serde_json::from_value(json!({"url":"https://demo.invalid/","ops":[
       {"op":"http","action":{"store":{"request":{"url":"/"},"response":{"body":"abc","headers":{"cache-control":"max-age=45"}}}}},
       {"op":"http","action":{"lookup":{"url":"/","headers":{"range":"bytes=1-1"}}}}
    ]}))?;
    let v = Storage::private()?.apply(batch)?.results;
    Ok(v[1]["response"]["status"] == 206 && v[1]["response"]["body"] == "Yg==")
}

fn check_v4() -> Any<bool> {
    use boa_engine::{Context, Source};
    use waypoint_storage::{scheduler::Scheduler, structured};
    let suite: Vec<Value> = serde_json::from_str(include_str!("../tests/web4.json"))?;
    let mut cases = vec![];
    for t in suite {
        let mut c = Context::default();
        let script = format!(
            "let verdict=null;(async()=>{{ {} }})().then(x=>verdict=x,e=>verdict=String(e))",
            t["js"].as_str().unwrap()
        );
        let service = Scheduler::new(Storage::private()?)?;
        let result = structured::install(&mut c)
            .and_then(|_| structured::idb::install(&mut c, service, scratch()))
            .and_then(|_| c.eval(Source::from_bytes(script.as_bytes())))
            .and_then(|_| c.run_jobs())
            .and_then(|_| c.eval(Source::from_bytes("verdict")))
            .and_then(|v| v.to_json(&mut c));
        let value = match result {
            Ok(v) => v.unwrap_or(Value::Null),
            Err(e) => json!({"error":e.to_string()}),
        };
        cases.push(json!({"area":t["area"],"name":t["name"],"result":value}));
    }
    let passed = cases.iter().filter(|v| v["result"] == true).count();
    let mut context = Context::default();
    let image=structured::install(&mut context).and_then(|_|context.eval(Source::from_bytes(
        r#"let bytes=new Uint8ClampedArray(new ArrayBuffer(20),4,8);bytes[0]=9;
        let x=new ImageData(bytes,1,2,{colorSpace:"display-p3"}),y=structuredClone(x);
        [x,y].map(i=>({width:i.width,height:i.height,first:i.data[0],space:String(i.colorSpace),offset:i.data.byteOffset}))"#
    ))).and_then(|v|v.to_json(&mut context)).ok().flatten();
    println!(
        "{}",
        json!({"passed":passed,"total":cases.len(),"cases":cases,"imageProbe":image})
    );
    Ok(passed == cases.len())
}

fn permission_probe(dir: &std::path::Path, path: &std::path::Path, pass: &[u8]) -> Any<bool> {
    use waypoint_storage::external::{Access, Broker};
    let selected = dir.join("private-choice.dat");
    fs::write(&selected, b"approved")?;
    let probe = (|| -> Any<bool> {
        let id = {
            let mut s = Storage::open(path, pass)?;
            let mut b = Broker::default();
            let h = b.grant_file(&scratch(), &selected, Access::Read, true)?;
            b.remember(&mut s, &scratch(), h, true)?
        };
        let mut s = Storage::open(path, pass)?;
        let mut b = Broker::default();
        let h = b.restore(&mut s, &scratch(), &id)?;
        let bytes = b.read_at(&scratch(), h, 0, 8)?;
        Ok(bytes == b"approved"
            && b.forget(&mut s, &scratch(), &id)?
            && b.read(&scratch(), h, &[]).is_err())
    })();
    fs::remove_file(selected)?;
    probe
}
