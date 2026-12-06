//! Qualidade automática por espectador.
//!
//! Cada espectador tem um nível (0 = melhor). O servidor desce de nível quando o
//! navegador avisa que o som engasgou, quando o envio pelo túnel trava ou quando o
//! espectador fica para trás; e sobe de novo devagar quando a conexão se mantém boa.
//!
//! O nível muda o formato do som (PCM 16 bits → μ-law 8 bits, menos amostras, mono)
//! e o máximo de quadros por segundo de vídeo enviados àquele espectador.
//!
//! Pacote de som enviado: [TAG_AUDIO, codec, canais, divisor, dados...]
//! - codec 0 = PCM i16 LE, 1 = μ-law (1 byte por amostra)
//! - taxa = taxa original / divisor
use std::time::{Duration, Instant};

pub const CODEC_PCM16: u8 = 0;
pub const CODEC_MULAW: u8 = 1;

pub struct Level {
    pub codec: u8,
    /// Divide a taxa de amostragem por este número.
    pub decim: usize,
    pub mono: bool,
    /// Intervalo mínimo entre quadros de vídeo para este espectador.
    pub video_gap: Duration,
    pub label: &'static str,
}

pub const LADDER: [Level; 5] = [
    Level { codec: CODEC_PCM16, decim: 1, mono: false, video_gap: Duration::ZERO, label: "máxima" },
    Level { codec: CODEC_MULAW, decim: 1, mono: false, video_gap: Duration::ZERO, label: "alta" },
    Level { codec: CODEC_MULAW, decim: 2, mono: false, video_gap: Duration::from_millis(66), label: "média" },
    Level { codec: CODEC_MULAW, decim: 2, mono: true, video_gap: Duration::from_millis(100), label: "baixa" },
    Level { codec: CODEC_MULAW, decim: 3, mono: true, video_gap: Duration::from_millis(200), label: "mínima" },
];

/// Nível inicial: μ-law estéreo, metade da banda do PCM puro, sem perda perceptível.
const START_LEVEL: usize = 1;
/// Depois de descer, espera isso antes de descer de novo (o buffer do navegador
/// ainda está se recuperando do engasgo anterior).
const DOWN_COOLDOWN: Duration = Duration::from_secs(4);
const UP_AFTER_MIN: Duration = Duration::from_secs(20);
const UP_AFTER_MAX: Duration = Duration::from_secs(160);
/// Um envio que demora mais que isso indica túnel congestionado.
pub const SLOW_SEND: Duration = Duration::from_millis(300);

// ---------------------------------------------------------------- controlador

pub struct Controller {
    level: usize,
    last_change: Instant,
    last_up: Option<Instant>,
    /// Quanto tempo sem problemas é preciso para subir de nível. Dobra quando uma
    /// subida dá errado logo em seguida (evita ficar oscilando).
    up_after: Duration,
}

impl Default for Controller {
    fn default() -> Self {
        Self { level: START_LEVEL, last_change: Instant::now(), last_up: None, up_after: UP_AFTER_MIN }
    }
}

impl Controller {
    pub fn level(&self) -> &'static Level {
        &LADDER[self.level]
    }
    pub fn index(&self) -> usize {
        self.level
    }

    /// Algo deu errado: piora a qualidade. Devolve `true` se o nível mudou.
    pub fn trouble(&mut self) -> bool {
        if self.level + 1 >= LADDER.len() || self.last_change.elapsed() < DOWN_COOLDOWN {
            return false;
        }
        if let Some(up) = self.last_up.take() {
            if up.elapsed() < Duration::from_secs(15) {
                self.up_after = (self.up_after * 2).min(UP_AFTER_MAX);
            }
        }
        self.level += 1;
        self.last_change = Instant::now();
        true
    }

    /// Relatório periódico do navegador. Devolve `true` se o nível mudou.
    pub fn report(&mut self, underruns: u32) -> bool {
        if underruns > 0 {
            return self.trouble();
        }
        if self.level > 0 && self.last_change.elapsed() >= self.up_after {
            self.level -= 1;
            self.last_change = Instant::now();
            self.last_up = Some(self.last_change);
            return true;
        }
        false
    }
}

// ---------------------------------------------------------------- codificador

/// Converte os pacotes PCM i16 da captura para o formato do nível atual.
#[derive(Default)]
pub struct AudioEncoder {
    /// Quadros que sobraram de um pacote (para dividir a taxa sem perder amostras).
    carry: Vec<f32>,
    last_decim: usize,
    last_mono: bool,
}

impl AudioEncoder {
    /// `pcm` = amostras i16 LE intercaladas, `channels` canais. Devolve o pacote pronto.
    pub fn encode(&mut self, tag: u8, pcm: &[u8], channels: usize, level: &Level) -> Vec<u8> {
        let channels = channels.max(1);
        if level.decim != self.last_decim || level.mono != self.last_mono {
            self.carry.clear();
            self.last_decim = level.decim;
            self.last_mono = level.mono;
        }
        let out_ch = if level.mono { 1 } else { channels };
        let mut out = Vec::with_capacity(4 + pcm.len());
        out.extend_from_slice(&[tag, level.codec, out_ch as u8, level.decim as u8]);

        let push = |out: &mut Vec<u8>, v: f32| {
            let s = (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            if level.codec == CODEC_MULAW {
                out.push(mulaw_encode(s));
            } else {
                out.extend_from_slice(&s.to_le_bytes());
            }
        };

        if level.decim == 1 && !level.mono {
            // Caminho rápido: só troca o codec.
            for b in pcm.chunks_exact(2) {
                push(&mut out, i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0);
            }
            return out;
        }

        self.carry
            .extend(pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0));
        let block = level.decim * channels;
        let usable = self.carry.len() - self.carry.len() % block;
        for frames in self.carry[..usable].chunks_exact(block) {
            // Média de `decim` quadros (filtro passa-baixa simples antes de reduzir a taxa).
            if level.mono {
                let sum: f32 = frames.iter().sum();
                push(&mut out, sum / frames.len() as f32);
            } else {
                for c in 0..channels {
                    let sum: f32 = frames.iter().skip(c).step_by(channels).sum();
                    push(&mut out, sum / level.decim as f32);
                }
            }
        }
        self.carry.drain(..usable);
        out
    }
}

/// G.711 μ-law.
pub fn mulaw_encode(s: i16) -> u8 {
    const BIAS: i32 = 0x84;
    const CLIP: i32 = 32635;
    let mut x = s as i32;
    let sign = if x < 0 {
        x = -x;
        0x80
    } else {
        0
    };
    x = x.min(CLIP) + BIAS;
    let exp = (31 - (x as u32).leading_zeros()) as i32 - 7;
    let mant = (x >> (exp + 3)) & 0x0F;
    !((sign | (exp << 4) | mant) as u8)
}

#[cfg(test)]
fn mulaw_decode(u: u8) -> i16 {
    let u = !u;
    let exp = ((u >> 4) & 7) as i32;
    let mant = (u & 0x0F) as i32;
    let x = (((mant << 3) + 0x84) << exp) - 0x84;
    if u & 0x80 != 0 {
        -x as i16
    } else {
        x as i16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mulaw_round_trip_is_close() {
        for s in (-32768i32..=32767).step_by(37) {
            let s = s as i16;
            let back = mulaw_decode(mulaw_encode(s)) as i32;
            let err = (back - s as i32).abs();
            // Erro relativo do μ-law: no máximo ~1/16 do valor (+ ruído perto de zero).
            assert!(err <= (s as i32).abs() / 16 + 8, "s={s} back={back}");
        }
    }

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn decimation_keeps_leftover_frames_between_packets() {
        let mut enc = AudioEncoder::default();
        let lvl = &LADDER[2]; // estéreo, metade da taxa
        // 3 quadros estéreo: produz 1, sobra 1.
        let a = enc.encode(2, &pcm(&[100, 200, 300, 400, 500, 600]), 2, lvl);
        assert_eq!(a.len(), 4 + 2);
        // Mais 1 quadro: completa o par que sobrou.
        let b = enc.encode(2, &pcm(&[700, 800]), 2, lvl);
        assert_eq!(b.len(), 4 + 2);
        assert_eq!(&b[..4], &[2, CODEC_MULAW, 2, 2]);
    }

    #[test]
    fn mono_level_outputs_one_channel() {
        let mut enc = AudioEncoder::default();
        let out = enc.encode(2, &pcm(&[0; 12]), 2, &LADDER[4]); // 6 quadros, ÷3 → 2 amostras
        assert_eq!(&out[..4], &[2, CODEC_MULAW, 1, 3]);
        assert_eq!(out.len(), 4 + 2);
    }

    #[test]
    fn controller_steps_down_with_cooldown() {
        let mut c = Controller::default();
        c.last_change -= DOWN_COOLDOWN;
        assert!(c.report(2));
        assert_eq!(c.index(), START_LEVEL + 1);
        assert!(!c.report(1)); // ainda no intervalo de espera
    }

    #[test]
    fn controller_climbs_back_after_quiet_period() {
        let mut c = Controller::default();
        c.last_change -= DOWN_COOLDOWN;
        assert!(c.trouble());
        assert!(!c.report(0)); // acabou de descer: ainda não sobe
        c.last_change -= UP_AFTER_MIN;
        assert!(c.report(0));
        assert_eq!(c.index(), START_LEVEL);
    }
}
