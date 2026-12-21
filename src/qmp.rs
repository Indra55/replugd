//! One command in flight. QMP can deliver the removal event before the command reply.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{ChildStdin, ChildStdout},
    time::{Duration, Instant},
};

pub struct Monitor {
    stream: BufReader<ChildStdout>,
    writer: ChildStdin,
    next: u32,
}

impl Monitor {
    pub fn connect(writer: ChildStdin, reader: ChildStdout) -> Result<Self> {
        rustix::io::ioctl_fionbio(&reader, true)?;
        let mut monitor = Self {
            stream: BufReader::new(reader),
            writer,
            next: 0,
        };
        ensure!(
            monitor
                .receive(Instant::now() + Duration::from_secs(10))?
                .get("QMP")
                .is_some(),
            "invalid greeting"
        );
        monitor.execute("qmp_capabilities", json!({}))?;
        Ok(monitor)
    }

    fn receive(&mut self, deadline: Instant) -> Result<Value> {
        let mut line = Vec::new();
        loop {
            ensure!(Instant::now() < deadline, "QMP timed out");
            ensure!(line.len() <= 65536, "oversized QMP message");
            match self.stream.read_until(b'\n', &mut line) {
                Ok(0) => bail!("QEMU closed the monitor"),
                Ok(_) => return Ok(serde_json::from_slice(&line)?),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    // The non-blocking stream is drained; block in poll() for
                    // the next byte until the deadline instead of sleeping in
                    // a 5 ms loop. The timeout also enforces the deadline.
                    let timeout = deadline.saturating_duration_since(Instant::now());
                    let ts = rustix::event::Timespec::try_from(timeout)?;
                    let mut pollfds = [rustix::event::PollFd::new(
                        self.stream.get_ref(),
                        rustix::event::PollFlags::IN,
                    )];
                    rustix::event::poll(&mut pollfds, Some(&ts))?;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    pub fn remove(&mut self) -> Result<()> {
        self.execute("device_del", json!({"id":"stick"})).map(drop)
    }

    pub fn attach(&mut self, media: &str) -> Result<()> {
        let usb = json!({
            "driver": "usb-storage",
            "bus": "xhci.0",
            "drive": media,
            "serial": "LAB0001",
            "id": "stick"
        });
        self.execute("device_add", usb).map(drop)
    }

    pub fn check_decoy(&mut self) -> Result<()> {
        let response = self.execute("query-blockstats", json!({"query-nodes":false}))?;
        verify_decoy_stats(&response)
    }

    fn execute(&mut self, command: &str, args: Value) -> Result<Value> {
        self.next += 1;
        let request = json!({"execute":command,"arguments":args,"id":self.next});
        writeln!(self.writer, "{request}")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        await_response(command, self.next, || self.receive(deadline))
    }
}

fn verify_decoy_stats(response: &Value) -> Result<()> {
    let disk = response
        .as_array()
        .context("invalid stats")?
        .iter()
        .find(|entry| entry["node-name"] == "decoy")
        .with_context(|| format!("no decoy stats {response}"))?;
    let stats = &disk["stats"];
    ensure!(
        stats["rd_operations"].as_u64().is_some_and(|r| r > 0)
            && stats["wr_operations"] == 0
            && stats["wr_bytes"] == 0
            && stats["unmap_operations"] == 0
            && stats["failed_wr_operations"] == 0,
        "unexpected decoy stats {stats}"
    );
    Ok(())
}

fn await_response(
    command: &str,
    id: u32,
    mut receive: impl FnMut() -> Result<Value>,
) -> Result<Value> {
    let mut reply = None;
    let mut deleted = command != "device_del";
    while reply.is_none() || !deleted {
        let mut msg = receive()?;
        if msg["event"] == "DEVICE_DELETED" && msg["data"]["device"] == "stick" {
            deleted = true;
        }
        if msg.get("event").is_some() {
            continue;
        }
        ensure!(
            reply.is_none() && msg["id"] == id,
            "unexpected QMP response {msg}"
        );
        if let Some(err) = msg.get("error") {
            bail!("{command} failed: {err}");
        }
        ensure!(msg.get("return").is_some(), "malformed QMP response");
        reply = Some(msg["return"].take());
    }
    reply.context("missing QMP reply")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_or_modified_decoy_is_not_a_pass() {
        let evidence = json!([{"node-name":"decoy","stats":{
            "rd_operations":1,"wr_operations":0,"wr_bytes":0,
            "unmap_operations":0,"failed_wr_operations":0
        }}]);
        verify_decoy_stats(&evidence).unwrap();
        assert!(verify_decoy_stats(&json!([])).is_err());
        for field in [
            "rd_operations",
            "wr_operations",
            "wr_bytes",
            "unmap_operations",
            "failed_wr_operations",
        ] {
            let mut changed = evidence.clone();
            changed[0]["stats"][field] = json!(if field == "rd_operations" { 0 } else { 1 });
            assert!(verify_decoy_stats(&changed).is_err());
        }
    }

    fn removal(messages: Vec<Value>) -> Result<Value> {
        let mut input = messages.into_iter();
        await_response("device_del", 1, || {
            input
                .next()
                .ok_or_else(|| anyhow::anyhow!("missing evidence"))
        })
    }

    #[test]
    fn requires_matching_event_and_reply_in_either_order() {
        let reply = json!({"id":1,"return":{}});
        let event = json!({"event":"DEVICE_DELETED","data":{"device":"stick"}});
        let unrelated = json!({"event":"DEVICE_DELETED","data":{"device":"other"}});
        assert!(removal(vec![event.clone(), reply.clone()]).is_ok());
        assert!(removal(vec![reply.clone(), event.clone()]).is_ok());
        assert!(removal(vec![reply, unrelated]).is_err());
        assert!(removal(vec![event]).is_err());
    }

    #[test]
    fn rejects_wrong_id_and_qmp_errors() {
        let deleted = json!({"event":"DEVICE_DELETED","data":{"device":"stick"}});
        assert!(removal(vec![deleted.clone(), json!({"id":2,"return":{}})]).is_err());
        assert!(
            removal(vec![
                deleted,
                json!({"id":1,"error":{"class":"DeviceNotFound"}})
            ])
            .is_err()
        );
    }
}
