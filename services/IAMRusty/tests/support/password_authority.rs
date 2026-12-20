//! A single disposable TLS authority. No provider token or key crosses the pipe.
use iam_configuration::password::{PasswordVerifier, SoftwareAuthority};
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
    id: Uuid,
}

impl Authority {
    pub fn start() -> Self {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ops/tests/custody/password_authority.py");
        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut child = Command::new(python)
            .arg("-B")
            .arg(script)
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("disposable password provider");
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let ready: serde_json::Value =
            serde_json::from_str(&line).expect("provider initialization");
        Self {
            child,
            output,
            origin: ready["origin"].as_str().unwrap().to_owned(),
            root: PathBuf::from(ready["root"].as_str().unwrap()),
            id: Uuid::new_v4(),
        }
    }

    pub fn profile(&self, version: u32) -> PasswordVerifier {
        PasswordVerifier::Standard(SoftwareAuthority {
            origin: self.origin.clone(),
            tls_group: "X25519MLKEM768".into(),
            token_file: self.root.join("password.token"),
            ca_file: self.root.join("ca.crt"),
            key_id: self.id,
            version,
            previous_until: (version == 2).then(|| chrono::Utc::now().timestamp() + 300),
            workers: 2,
        })
    }

    pub fn apply(&mut self, action: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{action}").unwrap();
        let mut result = String::new();
        self.output.read_line(&mut result).unwrap();
        assert!(result.trim() == "ok", "unexpected operator result");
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
