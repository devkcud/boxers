use crate::platform::binary;
use anyhow::Result;
use std::ffi::OsString;

pub(super) fn command(mut args: Vec<OsString>) -> Result<Vec<OsString>> {
    if args.first().is_some_and(|a| a == "winetricks") {
        args[0] = binary("winetricks")?.into_os_string();
    } else {
        args.insert(0, binary("wine")?.into_os_string());
    }
    Ok(args)
}
