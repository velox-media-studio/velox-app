mod common;

use common::{write_response, FakeServer};
use std::sync::{Arc, Mutex};
use velox_protocol::{HttpClient, HttpConfig};

#[tokio::test]
async fn local_requests_bypass_proxy_and_public_requests_use_it() {
    let direct = FakeServer::start(|_req, mut stream| {
        Box::pin(async move {
            let _ = write_response(&mut stream, 200, &[], b"direct").await;
        })
    })
    .await;
    let proxy_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let proxy_seen_handler = Arc::clone(&proxy_seen);
    let proxy = FakeServer::start(move |req, mut stream| {
        proxy_seen_handler.lock().unwrap().push(req.target.clone());
        Box::pin(async move {
            let _ = write_response(&mut stream, 200, &[], b"proxied").await;
        })
    })
    .await;
    let proxy_url = format!("http://{}", proxy.addr);
    std::env::set_var("HTTP_PROXY", &proxy_url);
    std::env::set_var("http_proxy", &proxy_url);
    std::env::set_var("ALL_PROXY", &proxy_url);
    std::env::set_var("all_proxy", &proxy_url);
    std::env::remove_var("NO_PROXY");
    std::env::remove_var("no_proxy");

    let client = HttpClient::new(HttpConfig::default()).unwrap();
    let local = client
        .read_small(&format!("{}/file", direct.base_url()), 100)
        .await
        .unwrap();
    assert_eq!(&local[..], b"direct");
    assert!(proxy_seen.lock().unwrap().is_empty());

    let public = client
        .read_small("http://8.8.8.8/resource", 100)
        .await
        .unwrap();
    assert_eq!(&public[..], b"proxied");
    let seen = proxy_seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].contains("8.8.8.8"), "proxy saw {:?}", seen[0]);
}
