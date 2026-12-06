//! 合成 bootstrap 子进程的有界管道收发及强停点等待。
use serde_json::Value;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub(super) fn spawn_request(worker: &Path, request: Value, secret: &[u8]) -> Child {
    let metadata = serde_json::to_vec(&request).unwrap();
    let mut child = Command::new(worker)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(&(metadata.len() as u32).to_be_bytes())
        .unwrap();
    stdin
        .write_all(&(secret.len() as u32).to_be_bytes())
        .unwrap();
    stdin.write_all(&metadata).unwrap();
    stdin.write_all(secret).unwrap();
    child
}
pub(super) fn finish(mut child: Child) -> (Value, Zeroizing<Vec<u8>>) {
    let deadline = Instant::now() + Duration::from_secs(40);
    // 输出有界（本切片 < 8 KiB），先有界等待；超时只终止本函数创建的 PID。
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("bootstrap worker exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut output = Zeroizing::new(Vec::new());
    child
        .stdout
        .take()
        .unwrap()
        .take(32768)
        .read_to_end(&mut output)
        .unwrap();
    assert!(child.wait().unwrap().success());
    assert!(output.len() >= 8);
    let metadata_len = u32::from_be_bytes(output[..4].try_into().unwrap()) as usize;
    let secret_len = u32::from_be_bytes(output[4..8].try_into().unwrap()) as usize;
    assert!(
        metadata_len <= 16384 && secret_len <= 128 && output.len() == 8 + metadata_len + secret_len
    );
    let value = serde_json::from_slice(&output[8..8 + metadata_len]).unwrap();
    (value, Zeroizing::new(output[8 + metadata_len..].to_vec()))
}

pub(super) fn wait_at_marker(marker: &Path, child: &mut Child, point: &str) {
    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        if let Ok(bytes) = std::fs::read(marker)
            && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
            && value["pid"] == child.id()
            && value["point"] == point
        {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("worker exited before fault marker: {status}");
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("fault marker timeout");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
