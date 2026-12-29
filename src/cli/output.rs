use std::io::{self, BufRead, BufReader, Read, Write};

pub(super) fn relay(reader: impl Read, mut out: impl Write) -> io::Result<()> {
    let mut reader = BufReader::new(reader);
    let mut sent = false;
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.by_ref().take(8192).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let duplicate = line.starts_with(b"pressure-vessel-wrap[")
            && [
                "]: W: Unable to create hard link ",
                "]: W: Falling back to copying,",
                "]: W: For best results, \"/opt/umu-data/",
            ]
            .iter()
            .any(|prefix| {
                line.windows(prefix.len())
                    .any(|part| part == prefix.as_bytes())
            });
        if duplicate {
            if !sent {
                writeln!(
                    out,
                    "boxers: Pressure Vessel is copying runtime files into private temporary storage. Use --verbose for details."
                )?;
                sent = true;
            }
        } else {
            out.write_all(&line)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_copy_warnings_are_condensed() -> io::Result<()> {
        let input=b"pressure-vessel-wrap[7]: W: Unable to create hard link x\npressure-vessel-wrap[7]: W: Falling back to copying, etc\nother error\n";
        let mut buf = Vec::new();
        relay(input.as_slice(), &mut buf)?;
        assert_eq!(buf.iter().filter(|c| **c == b'\n').count(), 2);
        assert!(buf.ends_with(b"other error\n"));
        Ok(())
    }
}
