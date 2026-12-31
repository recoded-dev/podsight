//! As much of a WebSocket as forwarding a port needs.

use std::io::{BufReader, Read, Result, Write};
use std::net::TcpStream;

/// Answers a request to open one. `key` is what the client sent along.
pub fn accept(stream: &mut TcpStream, key: &str) -> Result<()> {
    let proof = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let proof = base64(&sha1(proof.as_bytes()));
    write!(
        stream,
        "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-protocol: v4.channel.k8s.io\r\nsec-websocket-accept: {proof}\r\n\r\n"
    )
}

/// The next message of the client, or `None` if it is done.
pub fn read(stream: &mut BufReader<TcpStream>) -> Result<Option<Vec<u8>>> {
    loop {
        let mut head = [0; 2];
        stream.read_exact(&mut head)?;
        let length = match head[1] & 127 {
            126 => {
                let mut length = [0; 2];
                stream.read_exact(&mut length)?;
                usize::from(u16::from_be_bytes(length))
            }
            127 => panic!("tests don't send that much"),
            length => usize::from(length),
        };
        let mut mask = [0; 4];
        stream.read_exact(&mut mask)?;
        let mut message = vec![0; length];
        stream.read_exact(&mut message)?;
        for (place, byte) in message.iter_mut().enumerate() {
            *byte ^= mask[place % 4];
        }
        match head[0] & 15 {
            2 => return Ok(Some(message)),
            8 => return Ok(None),
            _ => {}
        }
    }
}

pub fn write(stream: &mut TcpStream, message: &[u8]) -> Result<()> {
    frame(stream, 2, message)
}

pub fn close(stream: &mut TcpStream) -> Result<()> {
    frame(stream, 8, &[])
}

fn frame(stream: &mut TcpStream, kind: u8, message: &[u8]) -> Result<()> {
    let length = u16::try_from(message.len()).expect("a short message");
    let mut frame = vec![128 | kind];
    match u8::try_from(length) {
        Ok(length) if length < 126 => frame.push(length),
        _ => {
            frame.push(126);
            frame.extend(length.to_be_bytes());
        }
    }
    frame.extend(message);
    stream.write_all(&frame)
}

/// Only for the handshake, which has nothing to do with security.
fn sha1(text: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut text = text.to_vec();
    let bits = text.len() as u64 * 8;
    text.push(128);
    while text.len() % 64 != 56 {
        text.push(0);
    }
    text.extend(bits.to_be_bytes());
    for block in text.chunks(64) {
        let mut words: Vec<u32> = block
            .chunks(4)
            .map(|word| u32::from_be_bytes(word.try_into().expect("four bytes")))
            .collect();
        for at in 16..80 {
            let word = words[at - 3] ^ words[at - 8] ^ words[at - 14] ^ words[at - 16];
            words.push(word.rotate_left(1));
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (at, word) in words.iter().enumerate() {
            let (mix, constant) = match at / 20 {
                0 => ((b & c) | (!b & d), 0x5A827999),
                1 => (b ^ c ^ d, 0x6ED9EBA1),
                2 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(mix)
                .wrapping_add(e)
                .wrapping_add(constant)
                .wrapping_add(*word);
            (a, b, c, d, e) = (next, a, b.rotate_left(30), c, d);
        }
        for (old, new) in state.iter_mut().zip([a, b, c, d, e]) {
            *old = old.wrapping_add(new);
        }
    }
    let mut hash = [0; 20];
    for (place, word) in hash.chunks_mut(4).zip(state) {
        place.copy_from_slice(&word.to_be_bytes());
    }
    hash
}

pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let mut all = [0; 4];
        all[1..=group.len()].copy_from_slice(group);
        let all = u32::from_be_bytes(all);
        for place in 0..4 {
            if place > group.len() {
                text.push('=');
            } else {
                let letter = all >> (18 - 6 * place) & 63;
                text.push(char::from(LETTERS[letter as usize]));
            }
        }
    }
    text
}
