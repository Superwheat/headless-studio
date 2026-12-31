use super::{Studio, Tool};
use crate::{Asked, Session, Told, engine};
use renium_ipc::Captured;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

const FPS: u32 = 15;
const LIMIT: u32 = 30 * FPS;

pub(super) fn extend(list: &mut Vec<Value>, tool: Tool) {
    let point = json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}});
    list.extend([
        tool("screen_capture","Return the viewport as a PNG. Supply both camera vectors for a temporary view.",
            json!({"capture_id":{"type":"string"},"datamodel_type":{"type":"string","enum":["Edit","Client","Server"]},
                "camera_position":point,"look_at_position":point}), &["capture_id","datamodel_type"]),
        tool("video_capture","Start recording the client or stop and return the video file. Up to 30 seconds.",
            json!({"is_start":{"type":"boolean"},"datamodel_type":{"type":"string","enum":["Client"]}}), &["is_start","datamodel_type"]),
    ]);
}

impl Session {
    pub(super) fn screen_capture(&mut self, a: &Value, asked: &Asked) -> Result<Told, String> {
        let on = match a["datamodel_type"].as_str() {
            Some("Server") => "server",
            Some("Client") => "client",
            Some("Edit") => "edit",
            _ if engine::status()?["play"] == "Stopped" => "edit",
            _ => "client",
        };
        if !a["camera_position"].is_null() || !a["look_at_position"].is_null() {
            let point = |key: &str| {
                serde_json::from_value::<[f32; 3]>(a[key].clone())
                    .map_err(|_| format!("{key} must have three numbers"))
            };
            let [x, y, z] = point("camera_position")?;
            let [tx, ty, tz] = point("look_at_position")?;
            if [x, y, z] == [tx, ty, tz] {
                return Err("the camera cannot look at its own position".into());
            }
            let code = format!(
                r#"
local c = workspace.CurrentCamera
assert(not _G.ReniumRestoreCamera,"A capture is already moving this camera")
local kind, frame, focus = c.CameraType, c.CFrame, c.Focus
_G.ReniumRestoreCamera = function()
    _G.ReniumRestoreCamera = nil
    if workspace.CurrentCamera == c then c.CameraType, c.CFrame, c.Focus = kind, frame, focus end
end
c.CameraType = Enum.CameraType.Scriptable
c.CFrame = CFrame.lookAt(Vector3.new({x},{y},{z}),Vector3.new({tx},{ty},{tz}))"#
            );
            self.tool("run", &json!({"on":on,"code":code}), asked)?;
            let _ = asked.camera.set(on);
        }
        self.tool("capture", &json!({"on":on}), asked)
    }

    pub(crate) fn restore_camera(&mut self, on: &str) -> Result<(), String> {
        self.engine()?
            .run(
                "if _G.ReniumRestoreCamera then _G.ReniumRestoreCamera() end",
                Some(on),
                Duration::from_secs(10),
            )
            .map(drop)
    }

    pub(super) fn video_capture(&mut self, a: &Value, asked: &Asked) -> Result<Told, String> {
        if a["is_start"].as_bool().ok_or("is_start is missing")? {
            if self.studio.video.is_some() {
                return Err("Stop the previous recording first".into());
            }
            let folder = tempfile::tempdir().map_err(|e| e.to_string())?;
            let args = json!({"path":folder.path().join("frame.png"),"on":"client","frames":LIMIT,"fps":FPS,
                "width":self.size.0.min(1280),"height":self.size.1.min(720),"timeout":0});
            self.tool("capture", &args, asked)?;
            // Acknowledge now. The client can act on this connection while the capture runs.
            let (id, path) = self.begun.take().unwrap();
            self.studio.video = Some(Video {
                id,
                path,
                folder,
                stopping: false,
                done: None,
            });
            return Ok(json!({"status":"recording"}).into());
        }
        let video = self
            .studio
            .video
            .as_mut()
            .filter(|v| !v.stopping)
            .ok_or("no recording is running")?;
        if let Some(done) = video.done.take() {
            return self.studio.video.take().unwrap().finish(done);
        }
        self.engine
            .as_mut()
            .ok_or_else(engine::none)?
            .finish(&json!({"path":video.path}))?;
        video.stopping = true;
        self.begun = Some((video.id, video.path.clone()));
        Ok(Value::Null.into())
    }
}

pub(super) struct Video {
    id: u64,
    path: String,
    folder: tempfile::TempDir,
    stopping: bool,
    done: Option<Result<Captured, String>>,
}

impl Studio {
    pub(crate) fn recording(&self) -> bool {
        self.video.as_ref().is_some_and(|v| v.done.is_none())
    }

    pub(crate) fn collect_video(
        &mut self,
        ended: &mut HashMap<u64, Result<Captured, String>>,
        over: bool,
    ) {
        if over {
            self.video = None;
        } else if let Some(v) = &mut self.video
            && !v.stopping
            && v.done.is_none()
        {
            v.done = ended.remove(&v.id);
        }
    }

    pub(crate) fn picture(
        &mut self,
        id: u64,
        path: &str,
        result: Result<Captured, String>,
    ) -> Result<Told, String> {
        if let Some(video) = self.video.take_if(|v| v.id == id) {
            video.finish(result)
        } else {
            result.map(|c| renium_headless::captured(path, &c).into())
        }
    }
}

impl Video {
    fn finish(self, result: Result<Captured, String>) -> Result<Told, String> {
        let c = result?;
        let path =
            movie(self.folder.path(), &c).map_err(|e| format!("writing the recording: {e}"))?;
        let partial = c.frames == LIMIT;
        let warnings = if partial {
            vec!["Recording reached the 30 second limit"]
        } else {
            vec![]
        };
        Ok(
            json!({"recording_id":path.file_stem().unwrap().to_string_lossy(),
            "status":if partial {"partial"} else {"completed"}, "frames":c.frames,
            "artifacts":{"video":path},"warnings":warnings})
            .into(),
        )
    }
}

// AVI with independently decodable PNG frames. Copy the recorder's compressed
// bytes straight to disk, keeping only the index in memory.
fn movie(folder: &Path, c: &Captured) -> io::Result<std::path::PathBuf> {
    let mut movie = tempfile::Builder::new()
        .prefix("renium-")
        .suffix(".avi")
        .tempfile()?;
    let mut out = io::BufWriter::new(movie.as_file_mut());
    let mut sizes = Vec::new();
    let mut bytes = 4u32; // movi
    let frame = |i| folder.join(format!("frame-{i:05}.png"));
    for i in 0..c.frames {
        let n = frame(i).metadata()?.len() as u32;
        bytes = bytes
            .checked_add(8 + n + (n & 1))
            .ok_or_else(|| io::Error::other("video exceeds AVI size limit"))?;
        sizes.push(n);
    }
    fn words(out: &mut impl Write, values: &[u32]) -> io::Result<()> {
        for v in values {
            out.write_all(&v.to_le_bytes())?;
        }
        Ok(())
    }
    let tag = |s: &[u8; 4]| u32::from_le_bytes(*s);
    let (w, h, n) = (c.width, c.height, c.frames);
    let max = sizes
        .iter()
        .copied()
        .max()
        .ok_or_else(|| io::Error::other("no recorded frames"))?;
    let length = bytes
        .checked_add(220 + 16 * n)
        .ok_or_else(|| io::Error::other("video exceeds AVI size limit"))?;
    // RIFF AVI, one stream. avih, strh and BITMAPINFOHEADER sizes exclude their chunk headers.
    #[rustfmt::skip]
    let header = [
        tag(b"RIFF"), length, tag(b"AVI "), tag(b"LIST"), 192, tag(b"hdrl"),
        tag(b"avih"), 56, 1_000_000 / FPS, max.saturating_mul(FPS), 0, 16,
        n, 0, 1, max, w, h, 0, 0, 0, 0,
        tag(b"LIST"), 116, tag(b"strl"),
        tag(b"strh"), 56, tag(b"vids"), tag(b"MPNG"), 0, 0, 0, 1, FPS,
        0, n, max, u32::MAX, 0, 0, w | (h << 16),
        tag(b"strf"), 40, 40, w, h, 1 | (24 << 16), tag(b"MPNG"), max, 0, 0, 0, 0,
        tag(b"LIST"), bytes, tag(b"movi"),
    ];
    words(&mut out, &header)?;
    for (i, &size) in (0..).zip(&sizes) {
        words(&mut out, &[tag(b"00dc"), size])?;
        io::copy(&mut File::open(frame(i))?, &mut out)?;
        if size & 1 != 0 {
            out.write_all(&[0])?;
        }
    }
    words(&mut out, &[tag(b"idx1"), 16 * n])?;
    let mut at = 4;
    for size in sizes {
        words(&mut out, &[tag(b"00dc"), 16, at, size])?;
        at += 8 + size + (size & 1);
    }
    out.flush()?;
    drop(out);
    Ok(movie.keep()?.1)
}
