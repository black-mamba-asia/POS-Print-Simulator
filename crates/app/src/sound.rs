//! Short "ding" when a job arrives. The audio device is opened only while
//! the sound plays, so an idle simulator holds no audio stream.

use std::time::Duration;

pub fn ding() {
    let _ = std::thread::Builder::new().name("ding".into()).spawn(|| {
        use rodio::source::{SineWave, Source};
        let Ok(mut sink) = rodio::DeviceSinkBuilder::open_default_sink() else { return };
        sink.log_on_drop(false);
        let tone = |f: f32, ms: u64| SineWave::new(f).take_duration(Duration::from_millis(ms)).amplify(0.15);
        sink.mixer().add(tone(1568.0, 70));
        std::thread::sleep(Duration::from_millis(80));
        sink.mixer().add(tone(2093.0, 110));
        std::thread::sleep(Duration::from_millis(220));
    });
}
