//! An earlier version of this library and the current one on the same account. `sync/check.sh against <commit>` runs it.
//! `OLD` and `NEW` are the two builds of examples/device.rs. Without them, both are the current one.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use common::Dice;
use common::http::Server;
use serde_json::{Value, json};
use tangent_sync::Account;

const EMAIL: &str = "ada@example.com";
const PASSWORD: &str = "correct horse battery staple";

struct Device {
    process: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
    folder: String,
}

impl Device {
    fn start(program: &str, server: &Server, folder: String) -> Device {
        std::fs::create_dir_all(&folder).unwrap();
        let mut process = Command::new(program).args([&server.url, &folder]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (to, from) = (process.stdin.take().unwrap(), BufReader::new(process.stdout.take().unwrap()));
        Device { process, to, from, folder }
    }

    fn ask(&mut self, command: Value) -> Result<Value, String> {
        writeln!(self.to, "{command}").unwrap();
        let mut line = String::new();
        self.from.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap_or_else(|_| panic!("a device stopped at {command}"));
        answer.get("ok").cloned().ok_or_else(|| answer["error"].to_string())
    }

    fn tell(&mut self, command: Value) {
        self.ask(command.clone()).unwrap_or_else(|why| panic!("{command}: {why}"));
    }

    /// Quits, and starts again with another version.
    fn restart(mut self, program: &str, server: &Server) -> Device {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
        Device::start(program, server, self.folder.clone())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
#[ignore = "needs Node and sync/server"]
fn versions_work_together() {
    let current = concat!(env!("CARGO_TARGET_TMPDIR"), "/../release/examples/device");
    let program = |name: &str| std::env::var(name).unwrap_or(current.into());
    let (old, new) = (program("OLD"), program("NEW"));
    let runs = std::env::var("RUNS").ok().and_then(|r| r.parse().ok()).unwrap_or(5);
    let first = std::env::var("START_SEED").ok().and_then(|r| r.parse::<u64>().ok()).unwrap_or(0);
    for run in first..first + runs {
        let mut dice = Dice(run);
        let server = &Server::start();
        let folder = format!("{}/versions-{}-{run}", env!("CARGO_TARGET_TMPDIR"), std::process::id());
        // The account is made by the old version in every other run.
        let programs = if run % 2 == 0 { [&old, &new, &old, &new] } else { [&new, &old, &new, &old] };
        let mut devices: Vec<Device> = programs.iter().enumerate().map(|(i, p)| Device::start(p, server, format!("{folder}/{i}"))).collect();
        Account::new(server).send_code(EMAIL, "sign-up", None).unwrap();
        devices[0].tell(json!(["create", EMAIL, server.code(EMAIL), PASSWORD]));
        for device in &mut devices[1..] {
            assert_eq!(device.ask(json!(["sign in", EMAIL, "", PASSWORD])), Err("\"CodeNeeded\"".into()));
            device.tell(json!(["sign in", EMAIL, server.code(EMAIL), PASSWORD]));
        }
        for step in 0..150 {
            let i = dice.roll(4);
            let kind = ["item", "password", "setting", "space", "visit"][dice.roll(5)];
            let name = format!("name {}", dice.roll(8));
            match dice.roll(20) {
                0..10 => {
                    let size = [3, 300, 30_000][dice.roll(3)];
                    let value = json!({"title": format!("{run} {step} ü"), "n": step, "more": "x".repeat(size), (format!("field {}", dice.roll(3))): step});
                    devices[i].tell(json!(["edit", kind, "p", name, value]));
                }
                10..12 => devices[i].tell(json!(["delete", kind, "p", name])),
                12 if step > 50 => {
                    // Updates the app: the same data with the newer version.
                    let device = devices.swap_remove(i);
                    devices.push(device.restart(&new, server));
                }
                _ => devices[i].tell(json!(["sync"])),
            }
        }
        for _ in 0..2 {
            devices.iter_mut().for_each(|d| d.tell(json!(["sync"])));
        }
        let lists: Vec<Value> = devices.iter_mut().map(|d| d.ask(json!(["list", "p"])).unwrap()).collect();
        assert!(lists[0].as_array().unwrap().len() > 5);
        for list in &lists[1..] {
            let other = |a: &Value, b: &Value| a.as_array().unwrap().iter().find(|c| !b.as_array().unwrap().contains(c)).map(|c| format!("{} {} at {}", c[0], c[1], c[2]));
            assert!(*list == lists[0], "run {run}: only one device has {:?}, only another has {:?}", other(&lists[0], list), other(list, &lists[0]));
        }
        drop(devices);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
