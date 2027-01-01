use herdr_client::{Client, Fault, Input, Output, Target, Viewer, endpoint, subscribe};
use std::{path::PathBuf, time::Duration};
use tokio::time::timeout;

#[tokio::test]
async fn absent_core_stays_absent() {
    let dir = std::env::temp_dir().join(format!("herdr-rs-missing-{}", std::process::id()));
    let t = Target {
        address: "t1".into(),
        created_ms: 1,
        core: "missing".into(),
    };
    assert!(matches!(
        Client::connect_existing(&dir.join("absent.sock"), t, None).await,
        Err(Fault::Down)
    ));
    assert!(!dir.exists());
}

#[tokio::test]
#[ignore = "run scripts/live.sh with hc 0.1.23"]
async fn isolated_core() {
    let socket = PathBuf::from(std::env::var_os("HERDR_TEST_SOCKET").unwrap());
    assert_eq!(endpoint::discover().unwrap(), socket);
    let (terminals, events) = subscribe(&socket).await.unwrap();
    assert_eq!(terminals.len(), 1);
    let t = &terminals[0];
    let target = Target {
        address: t.address.clone(),
        created_ms: t.created_ms,
        core: events.core_id().to_owned(),
    };
    let connect = |t| Client::connect_existing(&socket, t, Some("0.1.23"));
    let mut stale = target.clone();
    stale.core.push('x');
    assert!(matches!(connect(stale).await, Err(Fault::Refused)));
    let mut stale = target.clone();
    stale.created_ms += 1;
    assert!(matches!(
        connect(stale).await.unwrap().observe(80, 24).await,
        Err(Fault::Refused)
    ));
    let mut view = connect(target.clone())
        .await
        .unwrap()
        .interactive(Viewer {
            cols: 91,
            rows: 28,
            foreground: None,
            background: None,
            again: false,
        })
        .await
        .unwrap();
    let mut observer = connect(target.clone())
        .await
        .unwrap()
        .observe(60, 20)
        .await
        .unwrap();
    assert!(matches!(observer.recv().await, Some(Output::Grid(91, 28))));
    let mut read = Vec::new();
    view.input
        .send(Input::Typed(
            b"printf '%01024d\\r' {1..800}; printf '\\n%s%s\\n' TAIL MARK\r".to_vec(),
        ))
        .unwrap();
    timeout(Duration::from_secs(15), async {
        while let Some(Output::Bytes(batch)) = view.recv().await {
            batch.consume(|b| read.extend_from_slice(b));
            if read.windows(8).any(|w| w == b"TAILMARK") {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(read.len() > 800 * 1024 && read.windows(8).any(|w| w == b"TAILMARK"));
    view.input.claim_size(102, 31).unwrap();
    view.input.claim_size(78, 25).unwrap();
    view.input
        .send(Input::Typed(
            b"clear; printf '%s%s\\n' FINAL GRID\r".to_vec(),
        ))
        .unwrap();
    timeout(Duration::from_secs(10), async {
        let mut final_grid = false;
        let mut paint = Vec::new();
        loop {
            match observer.recv().await.unwrap() {
                Output::Grid(c, r) => {
                    paint.clear();
                    final_grid = (c, r) == (78, 25);
                }
                Output::Bytes(batch) => {
                    batch.consume(|b| paint.extend_from_slice(b));
                }
            }
            if final_grid && paint.windows(9).any(|w| w == b"FINALGRID") {
                break;
            }
        }
    })
    .await
    .unwrap();
    let sender = view.input.clone();
    let hold = view.park(Duration::from_secs(5));
    assert!(sender.claim_size(88, 22).is_err());
    let mut check = connect(target.clone())
        .await
        .unwrap()
        .observe(1, 1)
        .await
        .unwrap();
    assert!(matches!(check.recv().await, Some(Output::Grid(78, 25))));
    drop(hold);
    timeout(Duration::from_secs(5), async {
        loop {
            match check.recv().await.unwrap() {
                Output::Grid(200, 120) => break,
                Output::Bytes(batch) => {
                    batch.consume(|_| {});
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
}
