#![cfg(unix)]
use herdr_client::{Client, Input, Output, Target, Viewer};
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    time::{Duration, timeout},
};
async fn recv(s: &mut BufReader<UnixStream>) -> (u8, Vec<u8>) {
    let _ = s.read_u32_le().await.unwrap();
    let k = s.read_u8().await.unwrap();
    let mut b = vec![0; s.read_u32_le().await.unwrap() as usize];
    s.read_exact(&mut b).await.unwrap();
    (k, b)
}
async fn send(s: &mut BufReader<UnixStream>, id: u32, b: &[u8]) {
    s.write_u32_le(id).await.unwrap();
    s.write_u8(0).await.unwrap();
    s.write_u32_le(b.len() as u32).await.unwrap();
    s.write_all(b).await.unwrap();
}

#[tokio::test]
async fn consumption_while_the_keyboard_queue_is_full() {
    let path = std::env::temp_dir().join(format!("hr-{}.sock", std::process::id()));
    let socket = UnixListener::bind(&path).unwrap();
    let peer = tokio::spawn(async move {
        let mut s = BufReader::new(socket.accept().await.unwrap().0);
        s.read_line(&mut String::new()).await.unwrap();
        s.write_all(b"{\"result\":{\"core\":{\"id\":\"c\"},\"generation\":1,\"framed\":true,\"features\":[\"attach\",\"framed\",\"automatic_input\"]}}\n").await.unwrap();
        let t = json!({"address":"t1","created_ms":1,"cols":80,"rows":24});
        for result in [
            t.clone(),
            json!({"channel":7,"terminal":t,"automatic_input":true}),
        ] {
            recv(&mut s).await;
            send(&mut s, 0, json!({"result":result}).to_string().as_bytes()).await;
        }
        send(&mut s, 7, &[0xe4]).await;
        send(&mut s, 7, &[0xb8, 0xad]).await;
        s
    });
    let client = Client::connect_existing(
        &path,
        Target {
            address: "t1".into(),
            created_ms: 1,
            core: "c".into(),
        },
        None,
    )
    .await
    .unwrap();
    let mut view = client
        .interactive(Viewer {
            cols: 80,
            rows: 24,
            foreground: None,
            background: None,
            again: false,
        })
        .await
        .unwrap();
    let mut s = peer.await.unwrap();
    std::fs::remove_file(path).unwrap();
    let (Some(Output::Bytes(a)), Some(Output::Bytes(b))) = (view.recv().await, view.recv().await)
    else {
        panic!()
    };
    assert!(
        timeout(Duration::from_millis(30), s.fill_buf())
            .await
            .is_err()
    );
    for _ in 0..256 {
        view.input.send(Input::Typed(vec![97])).unwrap()
    }
    assert!(view.input.send(Input::Focus(true)).is_err());
    let mut data = Vec::new();
    for batch in [a, b] {
        batch.consume(|bytes| data.extend_from_slice(bytes));
    }
    assert_eq!(data, "中".as_bytes());
    timeout(Duration::from_secs(2), async {
        let mut typed = 0;
        let mut credits = Vec::new();
        for _ in 0..257 {
            match recv(&mut s).await {
                (0, b) if b == [97] => typed += 1,
                (1, b) => credits.push(u32::from_le_bytes(b.try_into().unwrap())),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!((typed, credits), (256, vec![3]));
        drop(view);
        assert_eq!(recv(&mut s).await, (2, vec![]));
    })
    .await
    .unwrap();
}
