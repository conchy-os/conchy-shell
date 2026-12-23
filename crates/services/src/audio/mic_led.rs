//! Mirror the confirmed default source state when no kernel trigger owns the LED.
use std::{fs, io, path::Path};

pub(super) fn sync(muted: bool) {
    if let Err(error) = update(Path::new("/sys/class/leds/platform::micmute"), muted)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::debug!(%error, "Cannot sync microphone LED");
    }
}

fn update(led: &Path, muted: bool) -> io::Result<()> {
    // Writing zero to brightness can detach an active kernel trigger.
    let triggers = fs::read_to_string(led.join("trigger"))?;
    if !triggers.split_whitespace().any(|name| name == "[none]") {
        return Ok(());
    }

    let brightness = led.join("brightness");
    let target = if muted { "1" } else { "0" };
    // Redundant writes may generate synthetic hotkey events on Bitland MIFS.
    if fs::read_to_string(&brightness)?.trim() != target {
        fs::write(brightness, target)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_mute_and_skips_redundant_writes() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let led = dir.path();
        let brightness = led.join("brightness");
        fs::write(led.join("trigger"), "[none] audio-micmute\n")?;
        fs::write(&brightness, "0\n")?;
        update(led, false)?;
        assert_eq!(fs::read_to_string(&brightness)?, "0\n");
        update(led, true)?;
        assert_eq!(fs::read_to_string(&brightness)?, "1");
        update(led, false)?;
        assert_eq!(fs::read_to_string(&brightness)?, "0");
        Ok(())
    }

    #[test]
    fn leaves_kernel_trigger_in_control() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let led = dir.path();
        fs::write(led.join("trigger"), "none [audio-micmute]\n")?;
        fs::write(led.join("brightness"), "1")?;
        update(led, false)?;
        assert_eq!(fs::read_to_string(led.join("brightness"))?, "1");
        Ok(())
    }
}
