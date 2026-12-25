/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! RTCSessionDescription, https://w3c.github.io/webrtc-pc/#rtcsessiondescription-class

use ak::Utf16String;
use libipc_rust::wire::Utf8String;
use libjs_rust::api::{Must, PrimitiveString, PropertyKey, Trace, Value, Vm};
use libwebrtcclient_rust::webrtc_client_client::messages;

use super::agent::{utf8_string_for_helper, utf16_string_from_helper};
use crate::bindings::WebIdlResult;
use crate::bindings::conversions::ToJs;
use crate::bindings::interface::{Ref, Wrappable, allocate, create_dictionary_object, set_dictionary_member};
use crate::bindings::world::BrandedCallContext;
use crate::bindings::world::StoredPromise;
use crate::bindings::world::with_call_context;

// https://w3c.github.io/webrtc-pc/#dom-rtcsdptype
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RTCSdpType {
    Offer,
    Pranswer,
    Answer,
    Rollback,
}

impl RTCSdpType {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Offer => "offer",
            Self::Pranswer => "pranswer",
            Self::Answer => "answer",
            Self::Rollback => "rollback",
        }
    }
}

// https://w3c.github.io/webrtc-pc/#dom-rtcsessiondescriptioninit
#[derive(Clone)]
pub(crate) struct RTCSessionDescriptionInit {
    pub(crate) r#type: RTCSdpType,
    pub(crate) sdp: Utf16String,
}

// https://w3c.github.io/webrtc-pc/#dom-rtclocalsessiondescriptioninit
pub(crate) struct RTCLocalSessionDescriptionInit {
    pub(crate) r#type: Option<RTCSdpType>,
    pub(crate) sdp: Utf16String,
}

// https://w3c.github.io/webrtc-pc/#rtcsessiondescription-class
#[derive(Trace)]
pub(crate) struct RTCSessionDescription {
    #[gc(untraced = "an enum holds no cells")]
    r#type: RTCSdpType,
    sdp: Utf16String,
}

impl Wrappable for RTCSessionDescription {}

impl RTCSessionDescription {
    pub(super) fn create(vm: &Vm, r#type: RTCSdpType, sdp: Utf16String) -> Ref<Self> {
        allocate(vm, |_| Self { r#type, sdp })
    }

    /// The description with a candidate gathered for it, or if the message is that there are no more, with that.
    pub(super) fn with_candidate(&self, vm: &Vm, message: &messages::OnIceCandidate) -> Ref<Self> {
        let sdp = utf8_string_for_helper(&self.sdp);
        let text = |string: &Utf8String| String::from_utf8_lossy(string.as_bytes()).into_owned();
        let sdp = sdp_with_candidate(
            &text(&sdp),
            message.sdp_mid.as_ref().map(text).as_deref(),
            message.sdp_mline_index,
            message.candidate.as_ref().map(text).as_deref(),
        );
        Self::create(vm, self.r#type, utf16_string_from_helper(&Utf8String::from(sdp)))
    }

    // https://w3c.github.io/webrtc-pc/#dom-sessiondescription
    pub(crate) fn construct(
        cx: &BrandedCallContext<'_>,
        description_init_dict: RTCSessionDescriptionInit,
    ) -> WebIdlResult<Ref<Self>> {
        Ok(allocate(cx.vm(), |_| Self {
            r#type: description_init_dict.r#type,
            sdp: description_init_dict.sdp,
        }))
    }

    // https://w3c.github.io/webrtc-pc/#dom-rtcsessiondescription-type
    pub(crate) fn r#type(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<RTCSdpType> {
        Ok(self.r#type)
    }

    // https://w3c.github.io/webrtc-pc/#dom-rtcsessiondescription-sdp
    pub(crate) fn sdp(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(self.sdp.clone())
    }

    // https://w3c.github.io/webrtc-pc/#dom-rtcsessiondescription-tojson
    pub(crate) fn to_json(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<RTCSessionDescriptionInit> {
        Ok(RTCSessionDescriptionInit {
            r#type: self.r#type,
            sdp: self.sdp.clone(),
        })
    }
}

/// Adds a candidate to the media section of the given mid, or else of the given index, or says in every section that
/// there are no more. https://www.rfc-editor.org/rfc/rfc8839#section-5.1
fn sdp_with_candidate(sdp: &str, mid: Option<&str>, index: Option<u32>, candidate: Option<&str>) -> String {
    let mut sections: Vec<String> = vec![String::new()];
    for line in sdp.split_inclusive('\n') {
        if line.starts_with("m=") {
            sections.push(String::new());
        }
        sections.last_mut().expect("there is always a section").push_str(line);
    }
    let has_line = |section: &str, line: &str| section.lines().any(|existing| existing.trim_end() == line);
    let add_line = |section: &mut String, line: &str| {
        if has_line(section, line) {
            return;
        }
        if !section.ends_with('\n') {
            section.push_str("\r\n");
        }
        section.push_str(line);
        section.push_str("\r\n");
    };
    let (_, media) = sections.split_first_mut().expect("there is always a section");
    match candidate {
        Some(candidate) => {
            let of_mid = mid.filter(|mid| !mid.is_empty()).and_then(|mid| {
                media
                    .iter()
                    .position(|section| has_line(section, &format!("a=mid:{mid}")))
            });
            let index = of_mid.or_else(|| usize::try_from(index.unwrap_or(0)).ok());
            if let Some(section) = index.and_then(|index| media.get_mut(index)) {
                add_line(section, &format!("a={}", candidate.strip_prefix("a=").unwrap_or(candidate)));
            }
        }
        None => {
            for section in media {
                add_line(section, "a=end-of-candidates");
            }
        }
    }
    sections.concat()
}

#[cfg(test)]
mod tests {
    use super::sdp_with_candidate;

    const SDP: &str = "v=0\r\ns=-\r\nm=audio 9 X 111\r\na=mid:a\r\nm=video 9 X 96\r\na=mid:b\r\n";
    const CANDIDATE: &str = "candidate:1 1 udp 1 192.0.2.1 5000 typ host";

    #[test]
    fn candidates_go_into_their_media_section() {
        let first = "v=0\r\ns=-\r\nm=audio 9 X 111\r\na=mid:a\r\na=candidate:1 1 udp 1 192.0.2.1 5000 typ host\r\nm=video 9 X 96\r\na=mid:b\r\n";
        assert_eq!(sdp_with_candidate(SDP, Some("a"), Some(1), Some(CANDIDATE)), first);
        assert_eq!(sdp_with_candidate(SDP, Some(""), Some(0), Some(CANDIDATE)), first);
        assert_eq!(sdp_with_candidate(SDP, None, None, Some(CANDIDATE)), first);
        assert_eq!(
            sdp_with_candidate(SDP, Some("b"), Some(0), Some(CANDIDATE)),
            format!("{SDP}a={CANDIDATE}\r\n")
        );
        assert_eq!(sdp_with_candidate(first, Some("a"), Some(0), Some(CANDIDATE)), first);
        assert_eq!(sdp_with_candidate(SDP, None, Some(9), Some(CANDIDATE)), SDP);
    }

    #[test]
    fn the_end_of_candidates_is_said_once_in_every_media_section() {
        let ended = "v=0\r\ns=-\r\nm=audio 9 X 111\r\na=mid:a\r\na=end-of-candidates\r\nm=video 9 X 96\r\na=mid:b\r\na=end-of-candidates\r\n";
        assert_eq!(sdp_with_candidate(SDP, None, None, None), ended);
        assert_eq!(sdp_with_candidate(ended, None, None, None), ended);
        assert_eq!(sdp_with_candidate("v=0\r\n", None, None, None), "v=0\r\n");
    }
}

/// Resolves the promise with a new RTCSessionDescriptionInit of the type and the SDP, whose object is created in the
/// realm of the promise.
pub(super) fn resolve_promise_with_session_description_init(
    vm: &Vm,
    promise: StoredPromise,
    r#type: RTCSdpType,
    sdp: &Utf16String,
) {
    with_call_context(vm, promise.realm(), |cx| {
        // NB: The object has its type before its sdp, unlike that of a converted dictionary, whose members are in
        //     lexicographical order.
        let init = create_dictionary_object(cx);
        let type_value = Value::from_string(PrimitiveString::create_from_ascii(vm, r#type.as_str().as_bytes()));
        set_dictionary_member(
            cx,
            init,
            const { &PropertyKey::from_constant_string("type") },
            type_value,
        )
        .must();
        let sdp_value = sdp.clone().to_js(cx).must();
        set_dictionary_member(cx, init, const { &PropertyKey::from_constant_string("sdp") }, sdp_value).must();
        promise.resolve(vm, Value::from_object(init));
    });
}
