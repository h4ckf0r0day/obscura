//! Isolated scheduling experiment only. No network or CDP. Do not report
//! these numbers as a crawl. The gap stands in for time a client keeps
//! the current document live between commands. A replacement runtime never
//! receives author code until selected, and never crosses its owner thread.
use obscura_js::runtime::ObscuraJsRuntime;
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

fn cycle(lanes: usize, gap: Duration, count: usize) {
    let start = Instant::now();
    let (tx, rx) = sync_channel(0);
    let mut handles = Vec::new();
    let mut commands = Vec::new();
    for lane in 0..lanes {
        let (activate, wait) = sync_channel(0);
        commands.push(activate);
        let complete = tx.clone();
        handles.push(std::thread::spawn(move || {
            let mut construct = Duration::ZERO;
            for index in (lane..count).step_by(lanes) {
                let begin = Instant::now();
                // Constant registration URL for this synthetic experiment.
                // Production must defer the module base to navigation commit.
                let mut runtime = ObscuraJsRuntime::with_base_url("https://example.test/");
                construct += begin.elapsed();
                assert_eq!(wait.recv().unwrap(), index);
                runtime.set_url("https://example.test/");
                runtime.set_dom(obscura_dom::parse_html(
                    "<!doctype html><body><main></main>",
                ));
                runtime.run_page_init();
                let result = runtime
                    .evaluate(
                        r#"(() => {
                  const clean = !(Object.prototype.hasOwnProperty.call(globalThis,'__laneMarker'))
                     && !Object.prototype.hasOwnProperty.call(Node.prototype,'__laneMarker')
                     && document.getElementById('previous') === null;
                  globalThis.__laneMarker = true;
                  Node.prototype.__laneMarker = true;
                  document.querySelector('main').id = 'previous';
                  return clean && document.querySelector('#previous') !== null;
                })()"#,
                    )
                    .unwrap();
                assert_eq!(result, serde_json::json!(true));
                if !gap.is_zero() {
                    std::thread::sleep(gap);
                }
                complete.send(index).unwrap();
                drop(runtime);
            }
            construct
        }));
    }
    drop(tx);
    let mut blocked = Vec::new();
    for index in 0..count {
        let begin = Instant::now();
        commands[index % lanes].send(index).unwrap();
        blocked.push(begin.elapsed());
        assert_eq!(rx.recv().unwrap(), index);
    }
    let total_construction: Duration = handles.into_iter().map(|h| h.join().unwrap()).sum();
    let elapsed = start.elapsed();
    blocked.sort();
    eprintln!(
        "lanes={lanes} gap={gap:?} n={count} wall={elapsed:?} ctor={total_construction:?} wait_p50={:?} wait_p90={:?}",
        blocked[count / 2],
        blocked[9 * count / 10]
    );
}

#[test]
#[ignore = "scheduling diagnostic only"]
fn compare_owner_thread_runtime_pipeline() {
    let _pin = ObscuraJsRuntime::new();
    for gap in [0, 4, 8] {
        for lanes in [1, 2, 2, 1] {
            cycle(lanes, Duration::from_millis(gap), 64);
        }
    }
}
