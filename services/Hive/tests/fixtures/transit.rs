//! Opt-in native companion. Only non-secret paths and fixture operations
//! cross the test pipe. The authority owns its process and transient keys.
use hive_configuration::custody::TransitProfile;
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
};
use uuid::Uuid;

pub struct Authority {
    child: Child,
    output: BufReader<ChildStdout>,
    origin: String,
    root: PathBuf,
}

impl Authority {
    pub fn start() -> Self {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|root| root.join("ops/tests/custody/openbao.py").is_file())
            .unwrap()
            .join("ops/tests/custody/openbao.py");
        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut child = Command::new(python)
            .arg(script)
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("Python OpenBao companion");
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let ready: serde_json::Value = serde_json::from_str(&line).expect("OpenBao initialization");
        Self {
            child,
            output,
            origin: ready["origin"].as_str().unwrap().to_owned(),
            root: PathBuf::from(ready["root"].as_str().unwrap()),
        }
    }

    pub fn profile(&self, mode: &str, organization: Option<Uuid>) -> TransitProfile {
        TransitProfile {
            reference: Uuid::new_v4().to_string(),
            mode: mode.to_owned(),
            organization: organization.map(|id| id.to_string()),
            origin: self.origin.clone(),
            tls_group: "X25519MLKEM768".into(),
            key: format!("test-{mode}"),
            ca_file: self.root.join("ca.crt").to_str().unwrap().to_owned(),
            token_file: self
                .root
                .join(format!("{mode}.token"))
                .to_str()
                .unwrap()
                .to_owned(),
        }
    }

    pub fn apply(&mut self, action: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{action}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "ok");
    }
}

impl Drop for Authority {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let result = self.child.wait();
        if !std::thread::panicking() {
            assert!(
                result.is_ok_and(|status| status.success()),
                "provider cleanup failed"
            );
        }
    }
}
