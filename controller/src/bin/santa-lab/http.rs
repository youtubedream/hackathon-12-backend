use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    net::TcpStream,
    time::Duration,
};

pub fn receive(
    stream: &mut TcpStream,
    mut handle: impl FnMut(&[u8]) -> io::Result<bool>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut data = [0; 2048];
    let mut size = 0;
    while size < data.len() {
        let n = stream.read(&mut data[size..])?;
        if n == 0 {
            break;
        }
        size += n;
        if handle(&data[..size])? {
            return Ok(());
        }
    }
    Err(io::Error::other("incomplete or oversized HTTP message"))
}

pub fn letter(wish: &str) -> Vec<u8> {
    let body = serde_json::json!({ "wish": wish }).to_string();
    format!("POST /letters HTTP/1.1\r\nHost: santa\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
}
const BAD_REQUEST: &[u8] =
    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

#[derive(Deserialize)]
struct Letter {
    wish: String,
}

#[derive(Serialize, Deserialize)]
struct Gift {
    gift: String,
}

fn body<'a>(
    bytes: &'a [u8],
    offset: usize,
    headers: &[httparse::Header<'_>],
) -> io::Result<Option<&'a [u8]>> {
    let length = headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-length"))
        .and_then(|h| std::str::from_utf8(h.value).ok())
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n <= 512)
        .ok_or_else(|| io::Error::other("invalid content length"))?;
    Ok(bytes.get(offset..offset + length))
}

pub fn reply(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut headers = [httparse::EMPTY_HEADER; 8];
    let mut request = httparse::Request::new(&mut headers);
    let offset = match request.parse(bytes) {
        Ok(httparse::Status::Partial) => return None,
        Ok(httparse::Status::Complete(offset))
            if request.method == Some("POST") && request.path == Some("/letters") =>
        {
            offset
        }
        _ => return Some(BAD_REQUEST.into()),
    };
    let letter: Letter = match body(bytes, offset, request.headers) {
        Ok(None) => return None,
        Ok(Some(data)) => match serde_json::from_slice(data) {
            Ok(letter) => letter,
            Err(_) => return Some(BAD_REQUEST.into()),
        },
        Err(_) => return Some(BAD_REQUEST.into()),
    };
    println!(
        "api request=\"POST /letters\" wish={:?} status=200",
        letter.wish
    );
    let json = serde_json::to_string(&Gift { gift: letter.wish }).unwrap();
    Some(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}", json.len()).into_bytes())
}

pub fn gift(bytes: &[u8]) -> io::Result<Option<String>> {
    let mut headers = [httparse::EMPTY_HEADER; 8];
    let mut response = httparse::Response::new(&mut headers);
    let offset = match response.parse(bytes) {
        Ok(httparse::Status::Partial) => return Ok(None),
        Ok(httparse::Status::Complete(offset)) if response.code == Some(200) => offset,
        _ => return Err(io::Error::other("unexpected HTTP response")),
    };
    let Some(data) = body(bytes, offset, response.headers)? else {
        return Ok(None);
    };
    let gift: Gift = serde_json::from_slice(data)?;
    Ok(Some(gift.gift))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_complete_messages_and_rejects_bad_requests() {
        let request = letter("train");
        for n in 0..request.len() {
            assert!(reply(&request[..n]).is_none());
        }
        let response = reply(&request).unwrap();
        for n in 0..response.len() {
            assert!(gift(&response[..n]).unwrap().is_none());
        }
        assert_eq!(gift(&response).unwrap().as_deref(), Some("train"));
        let custom = reply(&letter("絵本")).unwrap();
        assert_eq!(gift(&custom).unwrap().as_deref(), Some("絵本"));
        let bad = reply(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        assert!(gift(&bad).is_err());
    }
}
