//! 移动端共用的状态转换。JNI 和 VPN 文件描述符只在 Android 上使用。
#![cfg(any(target_os = "android", test))]

#[cfg(target_os = "android")]
mod android;

use i3t_agent::join::JoinRefusal;
use i3t_agent::node::StopError;
use i3t_agent::ping::Measurement;
use i3t_login::{AddressError, CancelOutcome, Error as LoginError};
use i3t_model::control::Route;
use i3t_model::local::PingOutcome;
use i3t_model::login::ProblemCode;
use serde_json::{Value, json};

fn check_cancellation(outcome: CancelOutcome) -> anyhow::Result<()> {
    match outcome {
        CancelOutcome::Cancelled => Ok(()),
        CancelOutcome::Denied | CancelOutcome::Withdrawn => anyhow::bail!("login.denied"),
        CancelOutcome::Expired => anyhow::bail!("login.expired"),
        CancelOutcome::Joined => anyhow::bail!("login.already_joined"),
        CancelOutcome::Unknown => anyhow::bail!("login.cancel_unconfirmed"),
    }
}

fn ping_result(measurement: &Measurement) -> Value {
    let report = &measurement.report;
    // 预热建连不计入测量。往返必须能归到同一条可用路径，否则只提示重测。
    if report.outcome == PingOutcome::Done
        && (measurement.route_changed
            || report.route_start != report.route_end
            || (!report.rtts_us.is_empty() && matches!(report.route_end, None | Some(Route::None))))
    {
        return json!({"outcome":"route_changed", "rttUs":null, "route":null});
    }
    json!({"rttUs":report.rtts_us.first(), "outcome":report.outcome, "route":report.route_end})
}

// RN 按用户当前语言显示入网错误。不要将服务端响应或底层 TLS 诊断当作本地化提示。
fn error_message(error: &anyhow::Error) -> String {
    if let Some(stop) = error.downcast_ref::<StopError>() {
        return match stop {
            StopError::NotJoined => "node.not_joined",
            StopError::Revoked => "node.revoked",
            StopError::Rejected => "node.rejected",
        }
        .to_owned();
    }
    if let Some(refusal) = error.downcast_ref::<JoinRefusal>() {
        return match refusal {
            JoinRefusal::NotAToken(_) => "login.invalid_token",
            JoinRefusal::Rejected(_) => "login.enrollment_rejected",
        }
        .to_owned();
    }
    if let Some(address) = error.downcast_ref::<AddressError>() {
        return match address {
            AddressError::Empty | AddressError::Invalid => "login.address",
            AddressError::NotHttps => "login.https",
            AddressError::Credentials => "login.credentials",
            AddressError::Query => "login.query",
        }
        .to_owned();
    }
    if let Some(login) = error.downcast_ref::<LoginError>() {
        return match login {
            LoginError::Unreachable(_) => "login.unreachable",
            LoginError::Certificate(_) => "login.certificate",
            LoginError::NotEnabled => "login.disabled",
            LoginError::WaitTimeout => "login.timeout",
            LoginError::BadAnswer(_) => "login.response",
            LoginError::Refused { problem, .. } => match problem.code {
                ProblemCode::TooMany => "login.too_many",
                ProblemCode::NotFound => "login.expired",
                ProblemCode::BadRequest => "login.rejected",
                ProblemCode::Internal | ProblemCode::Unknown => "login.server",
            },
        }
        .to_owned();
    }
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use i3t_model::local::PingReport;

    #[test]
    fn only_confirmed_cancellation_is_silent() {
        check_cancellation(CancelOutcome::Cancelled).unwrap();
        for (outcome, expected) in [
            (CancelOutcome::Unknown, "login.cancel_unconfirmed"),
            (CancelOutcome::Joined, "login.already_joined"),
            (CancelOutcome::Denied, "login.denied"),
            (CancelOutcome::Withdrawn, "login.denied"),
            (CancelOutcome::Expired, "login.expired"),
        ] {
            assert_eq!(error_message(&check_cancellation(outcome).unwrap_err()), expected);
        }
    }

    #[test]
    fn node_errors_use_mobile_keys_even_with_context() {
        for (stop, expected) in
            [(StopError::NotJoined, "node.not_joined"), (StopError::Revoked, "node.revoked"), (StopError::Rejected, "node.rejected")]
        {
            assert_eq!(error_message(&anyhow::Error::new(stop).context("stop")), expected);
        }
        let invalid = JoinRefusal::NotAToken("CLI instructions".into());
        let denied = JoinRefusal::Rejected("controller reply".into());
        assert_eq!(error_message(&invalid.into()), "login.invalid_token");
        assert_eq!(error_message(&denied.into()), "login.enrollment_rejected");
    }

    #[test]
    fn latency_requires_one_stable_route() {
        let direct = Route::Direct { addr: "192.0.2.1:4000".parse().unwrap() };
        let relay: Route = serde_json::from_value(json!({"via":"relay","relays":[17]})).unwrap();
        let mut sample = Measurement {
            report: PingReport {
                route_start: Some(direct.clone()),
                route_end: Some(direct.clone()),
                rtts_us: vec![12345],
                ..PingReport::default()
            },
            route_changed: false,
        };
        assert_eq!(ping_result(&sample), json!({"outcome":"done","rttUs":12345,"route":direct}));
        let retry = json!({"outcome":"route_changed","rttUs":null,"route":null});
        sample.route_changed = true; // 切走又切回，首尾仍相同。
        assert_eq!(ping_result(&sample), retry);
        sample.route_changed = false;
        sample.report.route_start = Some(relay);
        assert_eq!(ping_result(&sample), retry);
        sample.report.route_start = None;
        sample.report.route_end = None;
        assert_eq!(ping_result(&sample), retry);
    }

    #[test]
    fn discovery_does_not_mask_the_original_failure() {
        let sample =
            Measurement { report: PingReport { outcome: PingOutcome::ConnectTimeout, ..PingReport::default() }, route_changed: true };
        assert_eq!(ping_result(&sample)["outcome"], "connect_timeout");
    }
}
