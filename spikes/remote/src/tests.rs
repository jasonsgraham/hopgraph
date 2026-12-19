use crate::Target;
use crate::proxy::Proxy;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

#[test]
fn urls_parse_into_provider_targets() {
    assert_eq!(
        Target::parse("s3://b/k/x.parquet").unwrap(),
        Target::S3 {
            bucket: "b".into(),
            key: "k/x.parquet".into()
        }
    );
    assert_eq!(
        Target::parse("gs://b").unwrap(),
        Target::Gcs {
            bucket: "b".into(),
            key: "".into()
        }
    );
    assert_eq!(
        Target::parse("az://c/dir/").unwrap(),
        Target::Azure {
            container: "c".into(),
            key: "dir/".into()
        }
    );
    assert_eq!(
        Target::parse(
            "hf://datasets/stanfordnlp/imdb@refs%2Fconvert%2Fparquet/plain_text/a.parquet"
        )
        .unwrap(),
        Target::Hf {
            kind: "datasets".into(),
            repo: "stanfordnlp/imdb".into(),
            revision: "refs%2Fconvert%2Fparquet".into(),
            path: "plain_text/a.parquet".into(),
        }
    );
    assert!(Target::parse("hf://datasets/only-owner").is_err());
    assert!(Target::parse("ftp://x/y").is_err());
}

#[test]
fn hugging_face_targets_resolve_to_download_urls_and_siblings() {
    let t = Target::parse("hf://datasets/o/n/dir/f.parquet").unwrap();
    assert!(
        t.hf_resolve_url()
            .unwrap()
            .ends_with("/datasets/o/n/resolve/main/dir/f.parquet")
    );
    assert_eq!(t.sibling("other.csv"), "hf://datasets/o/n/other.csv");
    let m = Target::parse("hf://models/o/n@v1/w.bin").unwrap();
    assert!(
        m.hf_resolve_url()
            .unwrap()
            .ends_with("/o/n/resolve/v1/w.bin")
    );
    assert_eq!(m.sibling("x"), "hf://models/o/n@v1/x");
    let h = Target::parse("http://127.0.0.1:8000/private/a/b.csv").unwrap();
    assert_eq!(
        h.sibling("private/c.csv"),
        "http://127.0.0.1:8000/private/c.csv"
    );
}

#[test]
fn base64_matches_rfc_4648_vectors() {
    for (raw, enc) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(crate::base64_std(raw.as_bytes()), enc);
    }
}

#[test]
fn the_proxy_forwards_both_ways_and_counts_bytes_from_the_server() {
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = upstream.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let (mut s, _) = upstream.accept().unwrap();
        let mut buf = [0u8; 5];
        s.read_exact(&mut buf).unwrap();
        s.write_all(&[7u8; 1000]).unwrap();
    });
    let p = Proxy::start(&addr).unwrap();
    let mut c = TcpStream::connect(("127.0.0.1", p.port)).unwrap();
    c.write_all(b"hello").unwrap();
    let mut got = Vec::new();
    c.read_to_end(&mut got).unwrap();
    assert_eq!(got, vec![7u8; 1000]);
    assert_eq!(p.bytes(), 1000);
}
