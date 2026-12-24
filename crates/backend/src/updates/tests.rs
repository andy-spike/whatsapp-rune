use std::io::{Read, Write};
use std::net::TcpListener;

use super::*;

const REPOSITORY: &str = "https://github.com/example/app";

fn outcome(current: &str, tag: &str) -> UpdateCheck {
    compare(current, &format!("{REPOSITORY}/releases/tag/{tag}")).unwrap()
}

#[test]
fn only_a_higher_version_is_newer() {
    for (current, tag, expected) in [
        ("0.1.0-beta.1", "v0.1.0-beta.2", Some("0.1.0-beta.2")),
        ("0.1.0-beta.9", "v0.1.0-beta.10", Some("0.1.0-beta.10")),
        ("0.1.0-beta.2", "v0.1.0", Some("0.1.0")),
        ("0.1.0", "v0.1.0", None),
        ("0.1.0", "v0.1.0-beta.2", None),
        ("0.2.0", "v0.1.9", None),
    ] {
        let expected = expected.map_or(UpdateCheck::UpToDate, |version| {
            UpdateCheck::Newer(version.to_owned())
        });
        assert_eq!(outcome(current, tag), expected, "{current} -> {tag}");
    }
}

#[test]
fn a_repository_without_releases_is_up_to_date() {
    assert_eq!(
        compare("0.1.0", &format!("{REPOSITORY}/releases")).unwrap(),
        UpdateCheck::UpToDate
    );
    assert_eq!(compare("0.1.0", "").unwrap(), UpdateCheck::UpToDate);
}

#[test]
fn an_unreadable_tag_is_an_error() {
    assert!(compare("0.1.0", &format!("{REPOSITORY}/releases/tag/nightly")).is_err());
}

#[test]
fn the_redirect_is_read_without_being_followed() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    let location = format!("{base}/releases/tag/v0.2.0");
    let handler = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut request = [0u8; 2048];
        let read = stream.read(&mut request).unwrap();
        write!(
            stream,
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        String::from_utf8_lossy(&request[..read]).into_owned()
    });
    assert_eq!(
        check(&base, "0.1.0").unwrap(),
        UpdateCheck::Newer("0.2.0".to_owned())
    );
    assert!(handler.join().unwrap().starts_with("GET /releases/latest "));
}

#[test]
fn failed_checks_are_retried_sooner_than_finished_ones() {
    assert!(UpdateCheck::Failed.next_delay() < UpdateCheck::UpToDate.next_delay());
    assert!(UpdateCheck::NotStarted.next_delay() < UpdateCheck::Failed.next_delay());
}
