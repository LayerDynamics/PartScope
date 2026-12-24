use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use thiserror::Error;

pub const PROTOCOL_VERSION: u32 = 1;
pub const HEADER_LEN: usize = 10;
pub const MAX_CONTROL_BYTES: usize = 1024 * 1024;
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
pub const FLAG_BINARY_FRAME: u8 = 0x01;

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("oversized frame: {0} bytes (max {1})")]
    FrameTooLarge(usize, usize),
    #[error("unknown message type: {0}")]
    UnknownMsgType(u8),
    #[error("invalid frame flags 0x{1:02x} for message type {0:?}")]
    InvalidFlags(MsgType, u8),
    #[error("malformed binary Frame payload: {0}")]
    MalformedFrame(String),
}

pub type Result<T> = std::result::Result<T, ProtoError>;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsgType {
    Hello = 1,
    Open = 2,
    Close = 3,
    CreateViewport = 4,
    ResizeViewport = 5,
    CameraInput = 6,
    SetRenderState = 7,
    SaveSnapshot = 8,
    DestroyViewport = 9,
    FrameAck = 10,
    Cancel = 11,
    AddFile = 12,
    RemoveFile = 13,

    HelloAck = 128,
    SceneOpened = 129,
    ViewportCreated = 130,
    Frame = 131,
    Progress = 132,
    StreamEnd = 133,
    Ack = 134,
    Error = 135,
    SceneUpdated = 136,
}

impl TryFrom<u8> for MsgType {
    type Error = ProtoError;
    fn try_from(v: u8) -> Result<Self> {
        Ok(match v {
            1 => Self::Hello,
            2 => Self::Open,
            3 => Self::Close,
            4 => Self::CreateViewport,
            5 => Self::ResizeViewport,
            6 => Self::CameraInput,
            7 => Self::SetRenderState,
            8 => Self::SaveSnapshot,
            9 => Self::DestroyViewport,
            10 => Self::FrameAck,
            11 => Self::Cancel,
            12 => Self::AddFile,
            13 => Self::RemoveFile,
            128 => Self::HelloAck,
            129 => Self::SceneOpened,
            130 => Self::ViewportCreated,
            131 => Self::Frame,
            132 => Self::Progress,
            133 => Self::StreamEnd,
            134 => Self::Ack,
            135 => Self::Error,
            136 => Self::SceneUpdated,
            other => return Err(ProtoError::UnknownMsgType(other)),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RawPacket {
    pub msg_type: u8,
    pub flags: u8,
    pub request_id: u32,
    pub payload: Vec<u8>,
}

pub fn max_payload_for(msg_type: MsgType) -> usize {
    if msg_type == MsgType::Frame {
        MAX_FRAME_BYTES
    } else {
        MAX_CONTROL_BYTES
    }
}

pub fn write_raw<W: Write>(w: &mut W, msg_type: MsgType, flags: u8, request_id: u32, payload: &[u8]) -> Result<()> {
    let cap = max_payload_for(msg_type);
    if payload.len() > cap {
        return Err(ProtoError::FrameTooLarge(payload.len(), cap));
    }
    let len_u32 = u32::try_from(payload.len())
        .map_err(|_| ProtoError::FrameTooLarge(payload.len(), cap))?;
    let mut header = [0u8; HEADER_LEN];
    header[0..4].copy_from_slice(&len_u32.to_le_bytes());
    header[4] = msg_type as u8;
    header[5] = flags;
    header[6..10].copy_from_slice(&request_id.to_le_bytes());
    w.write_all(&header)?;
    w.write_all(payload)?;
    w.flush()?;
    Ok(())
}

/// Persistent incremental frame reader that preserves partially read headers and
/// payloads across `WouldBlock` / `TimedOut` / `Interrupted` socket reads.
///
/// Headers (length cap, message type, and flags) are validated *before* allocating
/// the payload buffer.
#[derive(Debug, Default)]
pub struct FrameReader {
    header: [u8; HEADER_LEN],
    header_pos: usize,
    pending: Option<(usize, u8, u8, u32)>,
    payload: Vec<u8>,
    payload_pos: usize,
}

impl FrameReader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_partial(&self) -> bool {
        self.header_pos > 0 || self.pending.is_some()
    }

    pub fn reset(&mut self) {
        self.header_pos = 0;
        self.pending = None;
        self.payload.clear();
        self.payload_pos = 0;
    }

    pub fn next_packet<R: Read>(&mut self, r: &mut R) -> Result<Option<RawPacket>> {
        // Phase 1: read full 10-byte header incrementally.
        while self.pending.is_none() {
            match r.read(&mut self.header[self.header_pos..]) {
                Ok(0) => {
                    if self.header_pos == 0 {
                        return Ok(None);
                    }
                    return Err(ProtoError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("truncated IPC frame header ({}/{} bytes)", self.header_pos, HEADER_LEN),
                    )));
                }
                Ok(n) => {
                    self.header_pos += n;
                    if self.header_pos == HEADER_LEN {
                        let len_u32 = u32::from_le_bytes([
                            self.header[0],
                            self.header[1],
                            self.header[2],
                            self.header[3],
                        ]);
                        let len = len_u32 as usize;
                        let msg_type_u8 = self.header[4];
                        let flags = self.header[5];
                        let request_id = u32::from_le_bytes([
                            self.header[6],
                            self.header[7],
                            self.header[8],
                            self.header[9],
                        ]);
                        // Reset header cursor before returning any validation error.
                        self.header_pos = 0;

                        let msg_type = MsgType::try_from(msg_type_u8)?;
                        let allowed_flags = if msg_type == MsgType::Frame {
                            FLAG_BINARY_FRAME
                        } else {
                            0
                        };
                        if flags & !allowed_flags != 0 {
                            return Err(ProtoError::InvalidFlags(msg_type, flags));
                        }
                        let cap = max_payload_for(msg_type);
                        if len > cap {
                            return Err(ProtoError::FrameTooLarge(len, cap));
                        }
                        self.payload.clear();
                        self.payload.resize(len, 0);
                        self.payload_pos = 0;
                        self.pending = Some((len, msg_type_u8, flags, request_id));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ProtoError::Io(e)),
            }
        }

        // Phase 2: read full payload incrementally.
        let (len, msg_type, flags, request_id) = self.pending.unwrap();
        while self.payload_pos < len {
            match r.read(&mut self.payload[self.payload_pos..len]) {
                Ok(0) => {
                    self.reset();
                    return Err(ProtoError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("truncated IPC frame payload ({}/{} bytes)", self.payload_pos, len),
                    )));
                }
                Ok(n) => {
                    self.payload_pos += n;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ProtoError::Io(e)),
            }
        }

        self.pending = None;
        self.payload_pos = 0;
        let payload = std::mem::take(&mut self.payload);
        Ok(Some(RawPacket {
            msg_type,
            flags,
            request_id,
            payload,
        }))
    }
}

pub fn read_raw<R: Read>(r: &mut R) -> Result<Option<RawPacket>> {
    FrameReader::new().next_packet(r)
}

pub fn write_json<W: Write, T: Serialize>(w: &mut W, msg_type: MsgType, request_id: u32, body: &T) -> Result<()> {
    let bytes = serde_json::to_vec(body)?;
    write_raw(w, msg_type, 0, request_id, &bytes)
}

pub fn write_binary_frame<W: Write>(w: &mut W, request_id: u32, meta: &FrameMeta, image_bytes: &[u8]) -> Result<()> {
    let meta_bytes = serde_json::to_vec(meta)?;
    let total = 4usize
        .checked_add(meta_bytes.len())
        .and_then(|n| n.checked_add(image_bytes.len()))
        .ok_or(ProtoError::FrameTooLarge(usize::MAX, MAX_FRAME_BYTES))?;
    if total > MAX_FRAME_BYTES {
        return Err(ProtoError::FrameTooLarge(total, MAX_FRAME_BYTES));
    }
    let meta_len_u32 = u32::try_from(meta_bytes.len())
        .map_err(|_| ProtoError::FrameTooLarge(meta_bytes.len(), MAX_CONTROL_BYTES))?;
    let mut payload = Vec::with_capacity(total);
    payload.extend_from_slice(&meta_len_u32.to_le_bytes());
    payload.extend_from_slice(&meta_bytes);
    payload.extend_from_slice(image_bytes);
    write_raw(w, MsgType::Frame, FLAG_BINARY_FRAME, request_id, &payload)
}

pub fn decode_binary_frame(payload: &[u8]) -> Result<(FrameMeta, &[u8])> {
    if payload.len() < 4 {
        return Err(ProtoError::MalformedFrame("missing meta length".into()));
    }
    let meta_len = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
    if meta_len == 0 || meta_len > MAX_CONTROL_BYTES {
        return Err(ProtoError::MalformedFrame(format!("invalid meta length {meta_len}")));
    }
    let meta_end = 4usize
        .checked_add(meta_len)
        .ok_or_else(|| ProtoError::MalformedFrame("meta length overflow".into()))?;
    if payload.len() < meta_end {
        return Err(ProtoError::MalformedFrame("truncated meta JSON".into()));
    }
    let meta: FrameMeta = serde_json::from_slice(&payload[4..meta_end])?;
    Ok((meta, &payload[meta_end..]))
}

// ---------- Control message types ----------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Hello {
    pub protocol_version: u32,
    #[serde(default)]
    pub client_capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HelloAck {
    pub protocol_version: u32,
    pub server_version: String,
    pub backends: Vec<String>,
    pub capabilities: Vec<String>,
    pub gpu_adapter: String,
    pub is_software: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpenRequest {
    pub path: String,
    #[serde(default = "default_linear_tol")]
    pub linear_deflection: f64,
    #[serde(default = "default_angular_tol")]
    pub angular_deflection: f64,
    #[serde(default)]
    pub preferred_backend: Option<String>,
}
fn default_linear_tol() -> f64 { 0.1 }
fn default_angular_tol() -> f64 { 0.35 }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PartProperties {
    pub area_mm2: f64,
    pub volume_mm3: Option<f64>,
    pub center_mm: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SceneNodeMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub properties: Option<PartProperties>,
    pub node_id: u32,
    pub parent_id: Option<u32>,
    #[serde(default)]
    pub file_id: u32,
    pub name: String,
    #[serde(default)]
    pub color: Option<[u8; 4]>,
    pub is_construction: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AddFileRequest {
    pub scene_id: u32,
    pub path: String,
    #[serde(default = "default_linear_tol")]
    pub linear_deflection: f64,
    #[serde(default = "default_angular_tol")]
    pub angular_deflection: f64,
    #[serde(default)]
    pub transform_f64: Option<[f64; 16]>,
    #[serde(default)]
    pub preferred_backend: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RemoveFileRequest {
    pub scene_id: u32,
    pub file_id: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SceneUpdated {
    pub scene_id: u32,
    pub file_id: u32,
    pub added_nodes: Vec<SceneNodeMeta>,
    pub total_triangle_count: usize,
    pub total_face_count: usize,
    pub bbox_min: Option<[f64; 3]>,
    pub bbox_max: Option<[f64; 3]>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NodeOpacity {
    pub node_id: u32,
    pub opacity: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SceneOpened {
    pub scene_id: u32,
    pub backend: String,
    pub unit_reported: Option<String>,
    pub solid_count: usize,
    pub shell_count: usize,
    pub face_count: usize,
    pub edge_count: usize,
    pub triangle_count: usize,
    pub point_count: usize,
    pub bbox_min: Option<[f64; 3]>,
    pub bbox_max: Option<[f64; 3]>,
    pub warnings: Vec<String>,
    pub nodes: Vec<SceneNodeMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CloseRequest {
    pub scene_id: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreateViewportRequest {
    pub scene_id: u32,
    pub width: u32,
    pub height: u32,
    #[serde(default = "default_dpr")]
    pub dpr: f32,
}
fn default_dpr() -> f32 { 1.0 }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ViewportCreated {
    pub viewport_id: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResizeViewportRequest {
    pub viewport_id: u32,
    pub width: u32,
    pub height: u32,
    #[serde(default = "default_dpr")]
    pub dpr: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CameraAction {
    Orbit { d_yaw: f32, d_pitch: f32 },
    Pan { dx: f32, dy: f32 },
    Zoom { delta: f32 },
    Preset { view: ViewPreset },
    SetProjection { ortho: bool },
    SetUpAxis { axis: UpAxis },
    Fit,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ViewPreset {
    Iso,
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpAxis {
    Z,
    Y,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CameraInputRequest {
    pub viewport_id: u32,
    pub action: CameraAction,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RenderMode {
    Shaded,
    Edges,
    Wireframe,
    Xray,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SetRenderStateRequest {
    pub viewport_id: u32,
    pub mode: RenderMode,
    #[serde(default = "default_true")]
    pub show_grid: bool,
    #[serde(default = "default_scale")]
    pub interactive_scale: f32,
    #[serde(default = "default_true")]
    pub show_construction: bool,
    #[serde(default)]
    pub hidden_nodes: Vec<u32>,
    #[serde(default)]
    pub node_opacity: Vec<NodeOpacity>,
    #[serde(default)]
    pub isolated_nodes: Option<Vec<u32>>,
}
fn default_true() -> bool { true }
fn default_scale() -> f32 { 0.75 }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaveSnapshotRequest {
    pub viewport_id: u32,
    pub width: u32,
    pub height: u32,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DestroyViewportRequest {
    pub viewport_id: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FrameAckRequest {
    pub viewport_id: u32,
    pub frame_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CancelRequest {
    pub target_request_id: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FrameQuality {
    Interactive,
    Settled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Jpeg,
    Png,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScreenLabel {
    pub id: u32,
    pub x_px: f32,
    pub y_px: f32,
    pub text: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FrameMeta {
    pub viewport_id: u32,
    pub frame_seq: u64,
    pub width: u32,
    pub height: u32,
    pub quality: FrameQuality,
    pub format: ImageFormat,
    pub render_ms: f32,
    #[serde(default)]
    pub overlay_labels: Vec<ScreenLabel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub stage: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StreamEnd {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Ack {
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ErrorMsg {
    pub code: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrip_control_messages() {
        let mut buf = Vec::new();
        let hello = Hello {
            protocol_version: PROTOCOL_VERSION,
            client_capabilities: vec!["binary_frame".into()],
        };
        write_json(&mut buf, MsgType::Hello, 42, &hello).unwrap();
        let cam = CameraInputRequest {
            viewport_id: 7,
            action: CameraAction::Orbit { d_yaw: 0.25, d_pitch: -0.1 },
        };
        write_json(&mut buf, MsgType::CameraInput, 43, &cam).unwrap();

        let mut cur = Cursor::new(buf);
        let p1 = read_raw(&mut cur).unwrap().unwrap();
        assert_eq!(MsgType::try_from(p1.msg_type).unwrap(), MsgType::Hello);
        assert_eq!(p1.request_id, 42);
        assert_eq!(serde_json::from_slice::<Hello>(&p1.payload).unwrap(), hello);

        let p2 = read_raw(&mut cur).unwrap().unwrap();
        assert_eq!(MsgType::try_from(p2.msg_type).unwrap(), MsgType::CameraInput);
        assert_eq!(p2.request_id, 43);
        assert_eq!(serde_json::from_slice::<CameraInputRequest>(&p2.payload).unwrap(), cam);

        assert!(read_raw(&mut cur).unwrap().is_none());
    }

    #[test]
    fn roundtrip_binary_frame() {
        let meta = FrameMeta {
            viewport_id: 1,
            frame_seq: 99,
            width: 1280,
            height: 800,
            quality: FrameQuality::Settled,
            format: ImageFormat::Png,
            render_ms: 1.25,
            overlay_labels: vec![ScreenLabel {
                id: 1,
                x_px: 100.0,
                y_px: 200.0,
                text: "Ø 10.0 mm".into(),
                kind: "dimension".into(),
            }],
        };
        let png = b"\x89PNG\r\n\x1a\nfakedata";
        let mut buf = Vec::new();
        write_binary_frame(&mut buf, 5, &meta, png).unwrap();

        let mut cur = Cursor::new(buf);
        let pkt = read_raw(&mut cur).unwrap().unwrap();
        assert_eq!(pkt.flags, FLAG_BINARY_FRAME);
        assert_eq!(MsgType::try_from(pkt.msg_type).unwrap(), MsgType::Frame);
        let (decoded_meta, decoded_bytes) = decode_binary_frame(&pkt.payload).unwrap();
        assert_eq!(decoded_meta, meta);
        assert_eq!(decoded_bytes, png);
    }

    #[test]
    fn rejects_oversized_and_unknown_type() {
        let mut hdr = [0u8; HEADER_LEN];
        hdr[0..4].copy_from_slice(&((MAX_FRAME_BYTES as u32) + 1).to_le_bytes());
        hdr[4] = MsgType::Frame as u8;
        hdr[5] = FLAG_BINARY_FRAME;
        let mut cur = Cursor::new(hdr.to_vec());
        assert!(matches!(read_raw(&mut cur), Err(ProtoError::FrameTooLarge(_, _))));

        // Control packets have the tighter 1 MiB cap even before allocation.
        let mut ctrl_hdr = [0u8; HEADER_LEN];
        ctrl_hdr[0..4].copy_from_slice(&((MAX_CONTROL_BYTES as u32) + 1).to_le_bytes());
        ctrl_hdr[4] = MsgType::Hello as u8;
        let mut cur2 = Cursor::new(ctrl_hdr.to_vec());
        assert!(matches!(read_raw(&mut cur2), Err(ProtoError::FrameTooLarge(_, _))));

        // Unknown message type is rejected before allocating payload.
        let mut unk_hdr = [0u8; HEADER_LEN];
        unk_hdr[0..4].copy_from_slice(&(MAX_FRAME_BYTES as u32).to_le_bytes());
        unk_hdr[4] = 200;
        let mut cur3 = Cursor::new(unk_hdr.to_vec());
        assert!(matches!(read_raw(&mut cur3), Err(ProtoError::UnknownMsgType(200))));

        // Non-zero flags on control messages are rejected.
        let mut flag_hdr = [0u8; HEADER_LEN];
        flag_hdr[0..4].copy_from_slice(&0u32.to_le_bytes());
        flag_hdr[4] = MsgType::Hello as u8;
        flag_hdr[5] = FLAG_BINARY_FRAME;
        let mut cur4 = Cursor::new(flag_hdr.to_vec());
        assert!(matches!(read_raw(&mut cur4), Err(ProtoError::InvalidFlags(MsgType::Hello, _))));
    }

    #[test]
    fn rejects_truncated_header_and_payload() {
        for partial_len in 1..HEADER_LEN {
            let buf = vec![0u8; partial_len];
            let mut cur = Cursor::new(buf);
            assert!(
                matches!(read_raw(&mut cur), Err(ProtoError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof),
                "expected UnexpectedEof for {partial_len}-byte header"
            );
        }

        let mut buf = Vec::new();
        buf.extend_from_slice(&100u32.to_le_bytes());
        buf.push(MsgType::Hello as u8);
        buf.push(0);
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(b"short");
        let mut cur = Cursor::new(buf);
        assert!(matches!(read_raw(&mut cur), Err(ProtoError::Io(_))));
    }

    #[test]
    fn frame_reader_survives_timeout_splits() {
        struct SplitTimeoutReader {
            chunks: std::collections::VecDeque<std::result::Result<Vec<u8>, io::ErrorKind>>,
        }
        impl Read for SplitTimeoutReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                match self.chunks.pop_front() {
                    Some(Ok(data)) => {
                        let n = data.len().min(buf.len());
                        buf[..n].copy_from_slice(&data[..n]);
                        if n < data.len() {
                            self.chunks.push_front(Ok(data[n..].to_vec()));
                        }
                        Ok(n)
                    }
                    Some(Err(kind)) => Err(io::Error::new(kind, "simulated")),
                    None => Ok(0),
                }
            }
        }

        let hello = Hello {
            protocol_version: PROTOCOL_VERSION,
            client_capabilities: vec!["binary_frame".into()],
        };
        let mut wire = Vec::new();
        write_json(&mut wire, MsgType::Hello, 77, &hello).unwrap();
        let mut r = SplitTimeoutReader {
            chunks: vec![
                Ok(wire[..3].to_vec()),
                Err(io::ErrorKind::TimedOut),
                Ok(wire[3..12].to_vec()),
                Err(io::ErrorKind::WouldBlock),
                Ok(wire[12..].to_vec()),
            ]
            .into(),
        };
        let mut fr = FrameReader::new();
        assert!(matches!(fr.next_packet(&mut r), Err(ProtoError::Io(e)) if e.kind() == io::ErrorKind::TimedOut));
        assert!(fr.has_partial());
        assert!(matches!(fr.next_packet(&mut r), Err(ProtoError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock));
        assert!(fr.has_partial());
        let pkt = fr.next_packet(&mut r).unwrap().unwrap();
        assert!(!fr.has_partial());
        assert_eq!(pkt.request_id, 77);
        assert_eq!(serde_json::from_slice::<Hello>(&pkt.payload).unwrap(), hello);
        assert!(fr.next_packet(&mut r).unwrap().is_none());
    }

    #[test]
    fn decode_binary_frame_rejects_bad_meta_len() {
        assert!(matches!(decode_binary_frame(&[]), Err(ProtoError::MalformedFrame(_))));
        assert!(matches!(decode_binary_frame(&0u32.to_le_bytes()), Err(ProtoError::MalformedFrame(_))));
        assert!(matches!(decode_binary_frame(&u32::MAX.to_le_bytes()), Err(ProtoError::MalformedFrame(_))));
    }

    #[test]
    fn roundtrip_phase2a_messages_and_backwards_compat() {
        let mut buf = Vec::new();
        let add = AddFileRequest {
            scene_id: 3,
            path: "/tmp/bolt.step".into(),
            linear_deflection: 0.2,
            angular_deflection: 0.4,
            transform_f64: Some([
                1.0, 0.0, 0.0, 0.0,
                0.0, 1.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0,
                10.0, 20.0, 30.0, 1.0,
            ]),
            preferred_backend: None,
        };
        let rem = RemoveFileRequest { scene_id: 3, file_id: 2 };
        let upd = SceneUpdated {
            scene_id: 3,
            file_id: 2,
            added_nodes: vec![SceneNodeMeta {
                properties: None,
                node_id: 5,
                parent_id: None,
                file_id: 2,
                name: "bolt".into(),
                color: Some([120, 140, 160, 255]),
                is_construction: false,
            }],
            total_triangle_count: 120,
            total_face_count: 12,
            bbox_min: Some([0.0, 0.0, 0.0]),
            bbox_max: Some([10.0, 10.0, 10.0]),
            warnings: vec![],
        };
        let state = SetRenderStateRequest {
            viewport_id: 1,
            mode: RenderMode::Edges,
            show_grid: true,
            interactive_scale: 0.75,
            show_construction: false,
            hidden_nodes: vec![2, 4],
            node_opacity: vec![NodeOpacity { node_id: 5, opacity: 0.4 }],
            isolated_nodes: Some(vec![5]),
        };

        write_json(&mut buf, MsgType::AddFile, 10, &add).unwrap();
        write_json(&mut buf, MsgType::RemoveFile, 11, &rem).unwrap();
        write_json(&mut buf, MsgType::SceneUpdated, 12, &upd).unwrap();
        write_json(&mut buf, MsgType::SetRenderState, 13, &state).unwrap();

        let mut cur = Cursor::new(buf);
        let p1 = read_raw(&mut cur).unwrap().unwrap();
        assert_eq!(MsgType::try_from(p1.msg_type).unwrap(), MsgType::AddFile);
        assert_eq!(serde_json::from_slice::<AddFileRequest>(&p1.payload).unwrap(), add);

        let p2 = read_raw(&mut cur).unwrap().unwrap();
        assert_eq!(MsgType::try_from(p2.msg_type).unwrap(), MsgType::RemoveFile);
        assert_eq!(serde_json::from_slice::<RemoveFileRequest>(&p2.payload).unwrap(), rem);

        let p3 = read_raw(&mut cur).unwrap().unwrap();
        assert_eq!(MsgType::try_from(p3.msg_type).unwrap(), MsgType::SceneUpdated);
        assert_eq!(serde_json::from_slice::<SceneUpdated>(&p3.payload).unwrap(), upd);

        let p4 = read_raw(&mut cur).unwrap().unwrap();
        assert_eq!(MsgType::try_from(p4.msg_type).unwrap(), MsgType::SetRenderState);
        assert_eq!(serde_json::from_slice::<SetRenderStateRequest>(&p4.payload).unwrap(), state);

        // Legacy Phase 1 SetRenderState JSON without Phase 2a fields must deserialize cleanly.
        let legacy_json = br#"{"viewport_id":1,"mode":"shaded","show_grid":false,"interactive_scale":0.5}"#;
        let legacy: SetRenderStateRequest = serde_json::from_slice(legacy_json).unwrap();
        assert!(legacy.show_construction);
        assert!(legacy.hidden_nodes.is_empty());
        assert!(legacy.node_opacity.is_empty());
        assert!(legacy.isolated_nodes.is_none());

        // Legacy SceneNodeMeta without file_id/color must also deserialize cleanly.
        let legacy_node_json = br#"{"node_id":1,"parent_id":null,"name":"part","is_construction":false}"#;
        let legacy_node: SceneNodeMeta = serde_json::from_slice(legacy_node_json).unwrap();
        assert_eq!(legacy_node.file_id, 0);
        assert!(legacy_node.color.is_none());
    }
}
