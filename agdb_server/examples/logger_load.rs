//! Simple closed-loop load generator for a running `agdb_server`.
//!
//! Usage: `logger_load <base_url> <seconds> <concurrency>`
//!
//! Logs in as `admin`/`admin`, then hammers an authenticated user route and an
//! authenticated admin route and prints the throughput and latency percentiles.

use std::time::Duration;
use std::time::Instant;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let base = args
        .get(1)
        .cloned()
        .unwrap_or("http://localhost:3000".to_string());
    let seconds: u64 = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(10);
    let concurrency: usize = args.get(3).and_then(|a| a.parse().ok()).unwrap_or(64);
    let client = reqwest::Client::new();
    let token: String = client
        .post(format!("{base}/api/v1/user/login"))
        .json(&serde_json::json!({"username": "admin", "password": "admin"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let started = Instant::now();
    let mut tasks = Vec::new();

    for i in 0..concurrency {
        let client = client.clone();
        let token = token.clone();
        let base = base.clone();
        tasks.push(tokio::spawn(async move {
            let mut latencies = Vec::new();
            let mut failures = 0_u64;
            let mut n = i;

            while Instant::now() < deadline {
                let path = if n % 2 == 0 {
                    "/api/v1/db/list"
                } else {
                    "/api/v1/admin/user/list"
                };
                n += 1;
                let start = Instant::now();
                let status = client
                    .get(format!("{base}{path}"))
                    .bearer_auth(&token)
                    .send()
                    .await
                    .map(|r| r.status().as_u16())
                    .unwrap_or(0);
                latencies.push(start.elapsed().as_micros() as u64);

                if status != 200 {
                    failures += 1;
                }
            }

            (latencies, failures)
        }));
    }

    let mut all = Vec::new();
    let mut failures = 0;

    for task in tasks {
        let (latencies, f) = task.await.unwrap();
        all.extend(latencies);
        failures += f;
    }

    all.sort_unstable();
    let total = all.len();
    let elapsed = started.elapsed().as_secs_f64();
    println!(
        "requests={total} failures={failures} rps={:.0} p50_us={} p99_us={}",
        total as f64 / elapsed,
        all[total / 2],
        all[total * 99 / 100]
    );
}
