//! Pure-Rust Oracle TNS (Transparent Network Substrate) packet layer.
//!
//! Provides TNS v3.x packet framing (CONNECT / ACCEPT / REFUSE / REDIRECT / RESEND / DATA)
//! and an async live handshake probe so `zql-agent-oracle` can validate Oracle / OceanBase-Oracle
//! listener reachability, version, redirects, and error messages even without OCI Instant Client.

use crate::i18n::{self, Locale};
use crate::sql_util::format_host_port;
use bytes::{BufMut, BytesMut};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const TNS_HEADER_LEN: usize = 8;
pub const TNS_VERSION: u16 = 315; // Oracle 11g/12c/19c/21c compatible TNS version
pub const TNS_VERSION_MIN: u16 = 300;
pub const TNS_CONNECT_HEADER_LEN: usize = 58; // 8-byte packet header + 50-byte connect fixed fields
pub const MAX_TNS_CONNECT_DATA_LEN: usize = u16::MAX as usize - TNS_CONNECT_HEADER_LEN;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TnsPacketType {
    Connect = 1,
    Accept = 2,
    Ack = 3,
    Refuse = 4,
    Redirect = 5,
    Data = 6,
    Resend = 11,
    Marker = 12,
    Unknown = 255,
}

impl From<u8> for TnsPacketType {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::Connect,
            2 => Self::Accept,
            3 => Self::Ack,
            4 => Self::Refuse,
            5 => Self::Redirect,
            6 => Self::Data,
            11 => Self::Resend,
            12 => Self::Marker,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TnsPacket {
    pub packet_type: TnsPacketType,
    pub flags: u8,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TnsHandshakeOutcome {
    Accepted {
        protocol_version: u16,
        sdu_size: u16,
    },
    Refused {
        reason: String,
    },
    Redirected {
        target: String,
    },
    ResendRequested,
    UnexpectedPacket {
        packet_type: TnsPacketType,
    },
}

/// Encode a TNS CONNECT packet carrying an Oracle connect descriptor.
///
/// Rejects oversized descriptors whose total frame exceeds `u16::MAX` instead of silently
/// clamping the TNS packet header length and producing a corrupted frame.
pub fn encode_connect_packet(connect_data: &str) -> Result<Vec<u8>, String> {
    encode_connect_packet_for(connect_data, i18n::current_locale())
}

/// Encode a TNS CONNECT packet with localized error messages.
pub fn encode_connect_packet_for(connect_data: &str, locale: Locale) -> Result<Vec<u8>, String> {
    let data_bytes = connect_data.as_bytes();
    if data_bytes.len() > MAX_TNS_CONNECT_DATA_LEN {
        return Err(i18n::tns_descriptor_too_long(
            locale,
            data_bytes.len(),
            MAX_TNS_CONNECT_DATA_LEN,
        ));
    }
    let total_len = TNS_CONNECT_HEADER_LEN + data_bytes.len();
    let packet_len = total_len as u16;
    let data_len = data_bytes.len() as u16;

    let mut buf = BytesMut::with_capacity(total_len);
    // 8-byte TNS packet header
    buf.put_u16(packet_len); // Packet length (big-endian)
    buf.put_u16(0); // Packet checksum
    buf.put_u8(TnsPacketType::Connect as u8);
    buf.put_u8(0); // Reserved / flags
    buf.put_u16(0); // Header checksum

    // 50-byte TNS CONNECT fixed header (offsets 8..58)
    buf.put_u16(TNS_VERSION); // Version
    buf.put_u16(TNS_VERSION_MIN); // Compatible version
    buf.put_u16(0x0C41); // Service options
    buf.put_u16(8192); // Session Data Unit (SDU)
    buf.put_u16(65535); // Maximum Transmission Data Unit (TDU)
    buf.put_u16(0x7F08); // NT protocol characteristics
    buf.put_u16(0); // Line turnaround value
    buf.put_u16(1); // Value of 1 in hardware
    buf.put_u16(data_len); // Length of connect data
    buf.put_u16(TNS_CONNECT_HEADER_LEN as u16); // Offset to connect data (58)
    buf.put_u32(0); // Maximum receivable connect data
    buf.put_u8(0x41); // Connect flags 0
    buf.put_u8(0x41); // Connect flags 1
    // Trace cross facility item 1 & 2 + trace unique connection ID + large SDU/TDU (24 zero bytes)
    buf.put_bytes(0, 24);

    // Connect descriptor payload
    buf.put_slice(data_bytes);
    Ok(buf.to_vec())
}

/// Decode a single TNS response packet from an async stream.
pub async fn read_tns_packet<R: AsyncReadExt + Unpin>(reader: &mut R) -> std::io::Result<TnsPacket> {
    let mut header = [0u8; TNS_HEADER_LEN];
    reader.read_exact(&mut header).await?;
    let packet_len = u16::from_be_bytes([header[0], header[1]]) as usize;
    if packet_len < TNS_HEADER_LEN {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid TNS packet length {packet_len} < header length {TNS_HEADER_LEN}"),
        ));
    }
    let packet_type = TnsPacketType::from(header[4]);
    let flags = header[5];
    let payload_len = packet_len - TNS_HEADER_LEN;
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        reader.read_exact(&mut payload).await?;
    }
    Ok(TnsPacket {
        packet_type,
        flags,
        payload,
    })
}

/// Parse the semantic handshake outcome from a server TNS packet.
pub fn parse_handshake_response(packet: &TnsPacket) -> TnsHandshakeOutcome {
    match packet.packet_type {
        TnsPacketType::Accept => {
            let version = if packet.payload.len() >= 2 {
                u16::from_be_bytes([packet.payload[0], packet.payload[1]])
            } else {
                0
            };
            let sdu = if packet.payload.len() >= 6 {
                u16::from_be_bytes([packet.payload[4], packet.payload[5]])
            } else {
                0
            };
            TnsHandshakeOutcome::Accepted {
                protocol_version: version,
                sdu_size: sdu,
            }
        }
        TnsPacketType::Refuse => {
            // Refuse payload: [user_reason: u8, sys_reason: u8, data_len: u16, data...]
            let text = if packet.payload.len() > 4 {
                String::from_utf8_lossy(&packet.payload[4..])
                    .trim_matches('\0')
                    .trim()
                    .to_string()
            } else {
                String::from_utf8_lossy(&packet.payload).trim().to_string()
            };
            TnsHandshakeOutcome::Refused { reason: text }
        }
        TnsPacketType::Redirect => {
            // Redirect payload: [data_len: u16, data...]
            let text = if packet.payload.len() > 2 {
                String::from_utf8_lossy(&packet.payload[2..])
                    .trim_matches('\0')
                    .trim()
                    .to_string()
            } else {
                String::from_utf8_lossy(&packet.payload).trim().to_string()
            };
            TnsHandshakeOutcome::Redirected { target: text }
        }
        TnsPacketType::Resend => TnsHandshakeOutcome::ResendRequested,
        other => TnsHandshakeOutcome::UnexpectedPacket { packet_type: other },
    }
}

/// Perform a live pure-Rust TCP + Oracle TNS CONNECT handshake against `host:port`.
pub async fn probe_tns_endpoint(
    host: &str,
    port: u16,
    connect_descriptor: &str,
    timeout: Duration,
) -> Result<TnsHandshakeOutcome, String> {
    probe_tns_endpoint_for(host, port, connect_descriptor, timeout, i18n::current_locale()).await
}

/// Perform a live pure-Rust TCP + Oracle TNS CONNECT handshake against `host:port` with explicit locale.
pub async fn probe_tns_endpoint_for(
    host: &str,
    port: u16,
    connect_descriptor: &str,
    timeout: Duration,
    locale: Locale,
) -> Result<TnsHandshakeOutcome, String> {
    let addr = format_host_port(host, port);
    let connect_pkt = encode_connect_packet_for(connect_descriptor, locale)?;
    let mut stream = tokio::time::timeout(timeout, TcpStream::connect((host, port)))
        .await
        .map_err(|_| i18n::tns_connect_timeout(locale, &addr, timeout.as_secs().max(1)))?
        .map_err(|e| i18n::tns_tcp_connect_failed(locale, &addr, &e))?;

    tokio::time::timeout(timeout, async {
        stream.write_all(&connect_pkt).await?;
        stream.flush().await?;
        let first = read_tns_packet(&mut stream).await?;
        let outcome = parse_handshake_response(&first);
        if outcome == TnsHandshakeOutcome::ResendRequested {
            stream.write_all(&connect_pkt).await?;
            stream.flush().await?;
            let second = read_tns_packet(&mut stream).await?;
            Ok::<_, std::io::Error>(parse_handshake_response(&second))
        } else {
            Ok::<_, std::io::Error>(outcome)
        }
    })
    .await
    .map_err(|_| i18n::tns_handshake_timeout(locale, &addr))?
    .map_err(|e| i18n::tns_handshake_io_failed(locale, &addr, &e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    fn build_server_packet(ptype: TnsPacketType, payload: &[u8]) -> Vec<u8> {
        let len = (TNS_HEADER_LEN + payload.len()) as u16;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.push(ptype as u8);
        out.push(0);
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn encodes_connect_packet_with_exact_header_offsets() {
        let desc = "(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=localhost)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=ORCL)))";
        let pkt = encode_connect_packet(desc).unwrap();
        assert_eq!(pkt.len(), TNS_CONNECT_HEADER_LEN + desc.len());
        assert_eq!(u16::from_be_bytes([pkt[0], pkt[1]]) as usize, pkt.len());
        assert_eq!(pkt[4], TnsPacketType::Connect as u8);
        assert_eq!(u16::from_be_bytes([pkt[24], pkt[25]]) as usize, desc.len());
        assert_eq!(
            u16::from_be_bytes([pkt[26], pkt[27]]) as usize,
            TNS_CONNECT_HEADER_LEN
        );
        assert_eq!(&pkt[TNS_CONNECT_HEADER_LEN..], desc.as_bytes());
    }

    #[test]
    fn rejects_oversized_connect_descriptor_instead_of_clamping_header() {
        let huge = "A".repeat(MAX_TNS_CONNECT_DATA_LEN + 1);
        let err = encode_connect_packet_for(&huge, Locale::En).unwrap_err();
        assert!(err.contains("too long"), "err={err}");
    }

    #[tokio::test]
    async fn live_tns_handshake_handles_resend_then_accept_and_refuse() {
        // Test 1: Listener replies RESEND then ACCEPT
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let req1 = read_tns_packet(&mut sock).await.unwrap();
            assert_eq!(req1.packet_type, TnsPacketType::Connect);
            sock.write_all(&build_server_packet(TnsPacketType::Resend, &[]))
                .await
                .unwrap();

            let req2 = read_tns_packet(&mut sock).await.unwrap();
            assert_eq!(req2.packet_type, TnsPacketType::Connect);
            let accept_payload = [0x01, 0x3B, 0x00, 0x00, 0x20, 0x00]; // ver=315, sdu=8192
            sock.write_all(&build_server_packet(TnsPacketType::Accept, &accept_payload))
                .await
                .unwrap();
        });

        let outcome = probe_tns_endpoint(
            "127.0.0.1",
            port,
            "(DESCRIPTION=(CONNECT_DATA=(SERVICE_NAME=ORCL)))",
            Duration::from_secs(3),
        )
        .await
        .unwrap();
        assert_eq!(
            outcome,
            TnsHandshakeOutcome::Accepted {
                protocol_version: 315,
                sdu_size: 8192
            }
        );
        srv.await.unwrap();

        // Test 2: Listener replies REFUSE with ORA-12514
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port2 = listener2.local_addr().unwrap().port();
        let srv2 = tokio::spawn(async move {
            let (mut sock, _) = listener2.accept().await.unwrap();
            let _ = read_tns_packet(&mut sock).await.unwrap();
            let msg = b"(DESCRIPTION=(ERR=12514)(VSNNUM=318767104))";
            let mut payload = vec![0x22, 0x00];
            payload.extend_from_slice(&(msg.len() as u16).to_be_bytes());
            payload.extend_from_slice(msg);
            sock.write_all(&build_server_packet(TnsPacketType::Refuse, &payload))
                .await
                .unwrap();
        });

        let outcome2 = probe_tns_endpoint(
            "127.0.0.1",
            port2,
            "(DESCRIPTION=(CONNECT_DATA=(SERVICE_NAME=BAD)))",
            Duration::from_secs(3),
        )
        .await
        .unwrap();
        assert!(matches!(
            outcome2,
            TnsHandshakeOutcome::Refused { ref reason } if reason.contains("12514")
        ));
        srv2.await.unwrap();
    }
}
