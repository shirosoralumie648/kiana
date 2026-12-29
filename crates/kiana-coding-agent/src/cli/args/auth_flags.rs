//! Authentication-related CLI switches.

use super::{Args, CliConfigInput, InputFormat, Mode, option_value, push_error};

pub(super) fn parse_api_key_flag(args: &[String], index: &mut usize, result: &mut Args) -> bool {
    let arg = &args[*index];
    let (option, inline) = arg
        .split_once('=')
        .map_or((arg.as_str(), None), |(name, value)| (name, Some(value)));
    match option {
        "--account" => match option_value(inline, args, index) {
            Some(value) if !value.trim().is_empty() && result.account.is_none() => {
                result.account = Some(value.trim().to_owned());
            }
            _ => push_error(result, "--account requires a single non-empty alias"),
        },
        "--api-key" => match option_value(inline, args, index) {
            Some(value) => result.api_key = Some(value.to_owned().into()),
            None => push_error(result, "--api-key requires a value"),
        },
        "--api-key-stdin" if inline.is_none() => result.api_key_stdin = true,
        "--api-key-stdin" => push_error(result, "--api-key-stdin does not take a value"),
        _ => return false,
    }
    true
}

pub(super) fn validate_api_key_flags(result: &mut Args) {
    if !result.api_key_stdin {
        return;
    }
    if result.api_key.is_some() {
        push_error(result, "--api-key-stdin cannot be combined with --api-key");
    }
    if matches!(result.mode, Some(Mode::Rpc | Mode::Acp))
        || result.input_format == Some(InputFormat::StreamJson)
        || result
            .config_assignments
            .iter()
            .any(CliConfigInput::reads_stdin)
    {
        push_error(
            result,
            "--api-key-stdin cannot share stdin with RPC, ACP, stream-json or --settings -",
        );
    }
}
