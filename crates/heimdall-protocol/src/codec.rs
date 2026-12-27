use std::fmt;
use std::io;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Largest NDJSON message the transport accepts: 1 MiB of payload, excluding
/// the terminating newline. Anything longer is rejected before it is held in
/// memory in full.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// Transport-level failure while reading a message. After any of these the
/// stream position is undefined and the connection must be closed.
#[derive(Debug)]
pub enum CodecError {
    /// The message exceeds `MAX_MESSAGE_BYTES`.
    TooLarge,
    /// The connection closed in the middle of a message.
    Truncated,
    /// The underlying stream failed.
    Io(io::Error),
}

impl From<io::Error> for CodecError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("message exceeds the size limit"),
            Self::Truncated => f.write_str("connection closed mid-message"),
            Self::Io(error) => write!(f, "io error: {error}"),
        }
    }
}

/// Reads one NDJSON message, returning its bytes without the terminating
/// newline. `Ok(None)` means the client closed the connection cleanly between
/// messages.
pub async fn read_message<R>(reader: &mut R) -> Result<Option<Vec<u8>>, CodecError>
where
    R: AsyncBufRead + Unpin,
{
    let mut buf = Vec::new();
    // One byte past the limit, so a message that is too long shows up as a
    // missing newline instead of being split into two messages.
    let read = (&mut *reader)
        .take(MAX_MESSAGE_BYTES as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await?;

    if read == 0 {
        return Ok(None);
    }

    if buf.last() == Some(&b'\n') {
        buf.pop();
        return Ok(Some(buf));
    }

    if buf.len() > MAX_MESSAGE_BYTES {
        Err(CodecError::TooLarge)
    } else {
        Err(CodecError::Truncated)
    }
}

/// Writes one NDJSON message: the payload followed by a single newline.
/// The payload must not contain a newline; serialized JSON never does,
/// because line breaks inside strings are escaped.
pub async fn write_message<W>(writer: &mut W, message: &[u8]) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    debug_assert!(!message.contains(&b'\n'), "payload breaks NDJSON framing");

    let mut frame = Vec::with_capacity(message.len() + 1);
    frame.extend_from_slice(message);
    frame.push(b'\n');
    writer.write_all(&frame).await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{BufReader, DuplexStream};

    fn reader(bytes: &[u8]) -> BufReader<&[u8]> {
        BufReader::new(bytes)
    }

    #[tokio::test]
    async fn reads_message_without_newline() {
        let mut input = reader(b"hello\nworld\n");
        assert_eq!(
            read_message(&mut input).await.expect("first"),
            Some(b"hello".to_vec())
        );
        assert_eq!(
            read_message(&mut input).await.expect("second"),
            Some(b"world".to_vec())
        );
        assert_eq!(read_message(&mut input).await.expect("eof"), None);
    }

    #[tokio::test]
    async fn accepts_message_of_exactly_the_limit() {
        let mut payload = vec![b'x'; MAX_MESSAGE_BYTES];
        payload.push(b'\n');
        let mut input = reader(&payload);

        let message = read_message(&mut input).await.expect("read").expect("message");
        assert_eq!(message.len(), MAX_MESSAGE_BYTES);
    }

    #[tokio::test]
    async fn rejects_message_over_the_limit() {
        let mut payload = vec![b'x'; MAX_MESSAGE_BYTES + 1];
        payload.push(b'\n');
        let mut input = reader(&payload);

        let error = read_message(&mut input).await.expect_err("too large");
        assert!(matches!(error, CodecError::TooLarge));
    }

    #[tokio::test]
    async fn reports_truncated_message() {
        let mut input = reader(b"no newline at al");
        let error = read_message(&mut input).await.expect_err("truncated");
        assert!(matches!(error, CodecError::Truncated));
    }

    #[tokio::test]
    async fn writes_message_with_newline() {
        let (mut writer, reader_stream): (DuplexStream, DuplexStream) = tokio::io::duplex(64);
        write_message(&mut writer, b"hello").await.expect("write");

        let mut reader_stream = BufReader::new(reader_stream);
        let mut line = Vec::new();
        reader_stream
            .read_until(b'\n', &mut line)
            .await
            .expect("read frame");
        assert_eq!(line, b"hello\n");
    }
}
