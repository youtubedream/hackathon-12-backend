//! Linux process, network namespace and packet capture primitives.
use crate::{Result, STATE};
use std::{
    fs, io,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(crate) const BIN: &str = "/usr/local/bin/santa-lab";

pub(crate) fn checked(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    if !status.success() {
        return Err(format!("{command:?} exited with {status}").into());
    }
    Ok(())
}

pub(crate) struct Process(pub(crate) Child);

impl Process {
    pub(crate) fn alive(&mut self) -> Result<()> {
        if let Some(exit) = self.0.try_wait()? {
            return Err(format!("process {} exited with {exit}", self.0.id()).into());
        }
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.0.stdin.take().is_some() || self.0.kill().is_ok() {
            let _ = self.0.wait();
        }
    }
}

pub(crate) fn wait_for(label: &str, mut done: impl FnMut() -> Result<bool>) -> Result<()> {
    let start = Instant::now();
    while !done()? {
        if start.elapsed() >= Duration::from_secs(5) {
            return Err(format!("timeout waiting for {label}").into());
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

pub(crate) struct Namespace {
    anchor: Process,
    pub(crate) pid: String,
}

impl Namespace {
    pub(crate) fn healthy(&mut self) -> Result<()> {
        self.anchor.alive()
    }

    // A process keeps each namespace alive. No bind mounts or named host netns.
    pub(crate) fn create(name: &str) -> Result<Self> {
        let parent = fs::read_link("/proc/self/ns/net")?;
        let mut anchor = Process(
            Command::new("unshare")
                .args(["--net", "--", "sleep", "infinity"])
                .spawn()?,
        );
        let pid = anchor.0.id().to_string();
        let link = format!("/proc/{pid}/ns/net");
        wait_for(name, || {
            anchor.alive()?;
            Ok(fs::read_link(&link)? != parent)
        })?;
        let ns = fs::read_link(link)?;
        println!("node={name} pid={pid} netns={}", ns.display());
        fs::write(format!("{STATE}/{name}.pid"), &pid)?;
        let node = Self { anchor, pid };
        node.ip(&["link", "set", "lo", "up"])?;
        Ok(node)
    }

    pub(crate) fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new("nsenter");
        cmd.args(["--target", &self.pid, "--net", "--no-fork", "--", program]);
        cmd
    }

    pub(crate) fn ip(&self, args: &[&str]) -> Result<()> {
        checked(self.command("ip").args(args))
    }

    pub(crate) fn application(&self, role: &str) -> Command {
        let mut cmd = self.command("setpriv");
        cmd.args([
            "--reuid=65532",
            "--regid=65532",
            "--clear-groups",
            "--no-new-privs",
            BIN,
            role,
        ]);
        cmd
    }
}

pub(crate) struct Capture {
    process: Process,
    path: PathBuf,
}

impl Capture {
    pub(crate) fn start(
        router: &Namespace,
        port: &str,
        dir: &std::path::Path,
        side: &str,
        filter: &str,
    ) -> Result<Self> {
        let path = dir.join(format!("{side}.pcap"));
        let file = fs::File::create(&path)?;
        let mut process = Process(
            router
                .command("tcpdump")
                .args([
                    "-Z",
                    "root",
                    "-n",
                    "-p",
                    "-i",
                    port,
                    "--immediate-mode",
                    "-U",
                    "-s",
                    "0",
                    "-w",
                    "-",
                    filter,
                ])
                .stdout(Stdio::from(file))
                .spawn()?,
        );
        wait_for("pcap header", || {
            process.alive()?;
            Ok(fs::metadata(&path)?.len() >= 24)
        })?;
        Ok(Self { process, path })
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        self.process.alive()?;
        // SAFETY: this is the unreaped child created above, never a user-supplied PID.
        if unsafe { libc::kill(self.process.0.id() as i32, libc::SIGINT) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        wait_for("tcpdump exit", || Ok(self.process.0.try_wait()?.is_some()))?;
        if !self.process.0.wait()?.success() {
            return Err("tcpdump failed".into());
        }
        let output = Command::new("tcpdump")
            .args(["-nn", "-A", "-r"])
            .arg(&self.path)
            .output()?;
        let decoded = String::from_utf8_lossy(&output.stdout);
        if !output.status.success()
            || !decoded.contains("POST /letters HTTP/1.1")
            || !decoded.contains("HTTP/1.1 200 OK")
        {
            return Err(format!("missing HTTP exchange in {}", self.path.display()).into());
        }
        println!(
            "capture={} bytes={}",
            self.path.display(),
            fs::metadata(&self.path)?.len()
        );
        checked(
            Command::new("tcpdump")
                .args(["-nn", "-t", "-r"])
                .arg(&self.path),
        )
    }
}

pub(crate) fn save(path: &str, object: &impl serde::Serialize) -> Result<()> {
    let temp = format!("{path}.tmp");
    fs::write(&temp, serde_json::to_vec(object)?)?;
    fs::rename(temp, path)?;
    Ok(())
}
