//! Text-to-speech via `AVSpeechSynthesizer` (AVFAudio).

use std::cell::RefCell;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_avf_audio::{
    AVSpeechBoundary, AVSpeechSynthesisVoice, AVSpeechSynthesizer, AVSpeechUtterance,
};
use objc2_foundation::NSString;

thread_local! {
    static SYNTH: RefCell<Option<Retained<AVSpeechSynthesizer>>> = const { RefCell::new(None) };
}

fn synthesizer() -> Retained<AVSpeechSynthesizer> {
    SYNTH.with(|s| {
        s.borrow_mut()
            .get_or_insert_with(|| unsafe { AVSpeechSynthesizer::new() })
            .clone()
    })
}

pub fn speak(text: &str, rate: f32) {
    if text.trim().is_empty() {
        return;
    }
    let synth = synthesizer();
    unsafe {
        synth.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);

        let utterance = AVSpeechUtterance::initWithString(
            AVSpeechUtterance::alloc(),
            &NSString::from_str(text),
        );
        // Map the 0.0–1.0 UI rate onto a comfortable utterance rate band.
        utterance.setRate(rate.clamp(0.0, 1.0) * 0.5 + 0.25);
        // `nil` language selects the user's current system voice.
        utterance.setVoice(AVSpeechSynthesisVoice::voiceWithLanguage(None).as_deref());
        synth.speakUtterance(&utterance);
    }
}

pub fn stop_speaking() {
    SYNTH.with(|s| {
        if let Some(synth) = s.borrow().as_ref() {
            unsafe {
                synth.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
            }
        }
    });
}
