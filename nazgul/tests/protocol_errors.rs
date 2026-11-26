//! Error body conversion between the two protocols.
//!
//! Error bodies are protocol payloads: OpenAI wraps them in
//! `{"error": {...}}`, Anthropic in `{"type": "error", "error": {...}}` with an
//! optional top-level `request_id`. Error bodies are detected in both input and
//! output direction.

mod support;

use nazgul::LossKind;
use serde_json::json;
use support::*;

#[test]
fn openai_error_becomes_an_anthropic_error() {
    let (body, losses) = convert_output(
        OPENAI,
        ANTHROPIC,
        &openai_error(
            "invalid_request_error",
            "bad model",
            json!({"param": "model", "code": "invalid_model"}),
        ),
    );
    validate_anthropic_error(&body);
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert_eq!(body["error"]["message"], "bad model");
    expect_losses(
        &losses,
        &[
            ("/error/param", LossKind::Dropped),
            ("/error/code", LossKind::Dropped),
        ],
    );
}

#[test]
fn openai_error_types_are_mapped() {
    for (kind, expected) in [
        ("insufficient_quota", "billing_error"),
        ("server_error", "api_error"),
        ("future_error", "api_error"),
        ("rate_limit_error", "rate_limit_error"),
    ] {
        let (body, losses) = convert_output(OPENAI, ANTHROPIC, &openai_error(kind, "m", json!({})));
        validate_anthropic_error(&body);
        assert_eq!(body["error"]["type"], expected, "OpenAI error type {kind}");
        if kind != "rate_limit_error" {
            expect_loss_kind(&losses, LossKind::Approximated);
        }
    }
}

#[test]
fn anthropic_error_becomes_an_openai_error() {
    let (body, losses) = convert_output(
        ANTHROPIC,
        OPENAI,
        &anthropic_error(
            "rate_limit_error",
            "slow down",
            json!({"request_id": "req_1"}),
        ),
    );
    validate_openai_error(&body);
    assert_eq!(body["error"]["type"], "rate_limit_error");
    assert_eq!(body["error"]["message"], "slow down");
    expect_losses(&losses, &[("/request_id", LossKind::Dropped)]);
}

#[test]
fn anthropic_error_types_are_mapped() {
    for (kind, expected) in [
        ("billing_error", "insufficient_quota"),
        ("request_too_large", "invalid_request_error"),
        ("timeout_error", "api_error"),
        ("future_error", "api_error"),
        ("overloaded_error", "overloaded_error"),
    ] {
        let (body, losses) =
            convert_output(ANTHROPIC, OPENAI, &anthropic_error(kind, "m", json!({})));
        validate_openai_error(&body);
        assert_eq!(
            body["error"]["type"], expected,
            "Anthropic error type {kind}"
        );
        if kind == "overloaded_error" {
            assert!(losses.is_empty(), "{}", describe_losses(&losses));
        } else {
            expect_loss_kind(&losses, LossKind::Approximated);
        }
    }
}

#[test]
fn errors_are_detected_in_the_input_direction_too() {
    let (body, _losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &openai_error("invalid_request_error", "bad", json!({})),
    );
    validate_anthropic_error(&body);
    let (body, _losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &anthropic_error("invalid_request_error", "bad", json!({})),
    );
    validate_openai_error(&body);
}

#[test]
fn openai_error_extensions_are_reported() {
    let (_, losses) = convert_output(
        OPENAI,
        ANTHROPIC,
        &openai_error(
            "invalid_request_error",
            "m",
            json!({"misalignment": {"message": "steer"}}),
        ),
    );
    expect_losses(&losses, &[("/error/misalignment", LossKind::Dropped)]);
}

#[test]
fn malformed_error_bodies_are_rejected() {
    for body in [
        json!({"error": {"type": "api_error"}}),
        json!({"error": "not an object"}),
    ] {
        let error = convert_output_error(OPENAI, ANTHROPIC, &body);
        assert!(
            matches!(error, nazgul::Error::InvalidBody { .. }),
            "{body}: {error}"
        );
    }
}

#[test]
fn typeless_error_is_recovered_via_the_responses_dialect() {
    // A Responses error without `type` is invalid as a Chat error but valid as
    // a Responses error; the fallback chain decodes it and synthesizes a type.
    let (body, losses) = convert_output(OPENAI, ANTHROPIC, &json!({"error": {"message": "m"}}));
    validate_anthropic_error(&body);
    assert_eq!(body["error"]["message"], "m");
    expect_losses(&losses, &[("/error/type", LossKind::Synthesized)]);
}

#[test]
fn openai_shaped_error_from_an_anthropic_upstream_is_forwarded() {
    // DeepSeek's Anthropic-compatible endpoint answers unknown routes (and some
    // gateway errors) with an OpenAI-shaped error body. The payload is already
    // valid OpenAI output, so it can be forwarded unchanged.
    let body = json!({"error": {"message": "Not Found", "type": "not_found_error", "param": null, "code": "invalid_request_error"}});
    let (value, _losses) = convert_output(ANTHROPIC, OPENAI, &body);
    validate_openai_error(&value);
}

#[test]
fn anthropic_shaped_error_from_an_openai_upstream_is_converted() {
    // An Anthropic-shaped error body is still an error object; it is detected
    // by the OpenAI decoder and converted to the Anthropic error format.
    let (body, _losses) = convert_output(
        ANTHROPIC,
        OPENAI,
        &anthropic_error("api_error", "boom", json!({})),
    );
    validate_openai_error(&body);
    assert_eq!(body["error"]["message"], "boom");
}
