//! 音频输出：用 cpal 打开默认输出设备，把 APU 产生的 f32 采样通过环形缓冲送入声卡。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

pub struct AudioOutput {
    _stream: cpal::Stream,
    buf: Arc<Mutex<VecDeque<f32>>>,
    max_len: usize,
    pub sample_rate: u32,
}

impl AudioOutput {
    /// 尝试打开默认音频设备。没有可用设备时返回 None（程序静音运行）。
    pub fn start() -> Option<AudioOutput> {
        let host = cpal::default_host();
        let device = host.default_output_device()?;
        let supported = match device.default_output_config() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[音频] 读取默认输出配置失败: {}", e);
                return None;
            }
        };
        let sample_rate = supported.sample_rate().0;
        let channels = supported.channels() as usize;
        let config: cpal::StreamConfig = supported.config();
        let buf: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::with_capacity(sample_rate as usize)));
        let cb_buf = Arc::clone(&buf);
        let stream = device.build_output_stream(
            &config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let mut q = match cb_buf.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                for frame in data.chunks_mut(channels) {
                    let s = q.pop_front().unwrap_or(0.0);
                    for c in frame.iter_mut() {
                        *c = s;
                    }
                }
            },
            |err| eprintln!("[音频] 输出流错误: {}", err),
            None,
        );
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[音频] 创建输出流失败: {}", e);
                return None;
            }
        };
        if let Err(e) = stream.play() {
            eprintln!("[音频] 启动播放失败: {}", e);
            return None;
        }
        // 最多缓存约 100ms 的采样，避免声卡阻塞导致延迟累积
        let max_len = (sample_rate as usize / 10).max(512);
        Some(AudioOutput {
            _stream: stream,
            buf,
            max_len,
            sample_rate,
        })
    }

    /// 把 APU 新产生的采样追加进缓冲。
    pub fn push(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let mut q = match self.buf.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        q.extend(samples.iter().copied());
        while q.len() > self.max_len {
            q.pop_front();
        }
    }

    /// 丢弃缓冲中的残留采样（复位 / 换 ROM 时调用）。
    pub fn clear(&self) {
        if let Ok(mut q) = self.buf.lock() {
            q.clear();
        }
    }
}