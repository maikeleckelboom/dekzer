//! cargo run -p media-core --example inspect -- FILE [--stream ID] [--seek FRAME] [--frames COUNT] [--pcm]
//! Information and timing go to stderr. --pcm writes interleaved f32le to stdout.
use media_core::MediaSource;
use std::{
    env,
    error::Error,
    io::{self, Write},
    path::PathBuf,
    time::Instant,
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or("expected a media file")?);
    let mut stream = None;
    let mut seek = 0;
    let mut limit = u64::MAX;
    let mut pcm = false;
    let mut tags = false;
    let mut from_origin = false;
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .and_then(|v| v.into_string().ok())
                .ok_or("missing number")
        };
        match arg.to_str() {
            Some("--stream") => stream = Some(value()?.parse()?),
            Some("--seek") => seek = value()?.parse()?,
            Some("--frames") => limit = value()?.parse()?,
            Some("--pcm") => pcm = true,
            Some("--from-origin") => from_origin = true,
            Some("--tags") => tags = true,
            _ => return Err("unknown argument".into()),
        }
    }
    let start = Instant::now();
    let source = MediaSource::open(&path)?;
    eprintln!(
        "container={} provider={} default={:?}",
        source.container(),
        source.provider(),
        source.default_stream_id()
    );
    for stream in source.streams() {
        eprintln!("{stream:?}")
    }
    let mut reader = if from_origin {
        source.reconstruct_while(stream, seek, &|| true)?
    } else {
        source.select(stream)?
    };
    eprintln!(
        "selected={} rate={} length={:?} open_us={}",
        reader.stream_id(),
        reader.sample_rate(),
        reader.length(),
        start.elapsed().as_micros()
    );
    if tags {
        let now = Instant::now();
        let tags = media_core::read_tags(&path, true)?;
        eprintln!(
            "title={:?} artist={:?} cover_bytes={} tags_us={}",
            tags.title,
            tags.artist,
            tags.embedded_picture.as_ref().map_or(0, Vec::len),
            now.elapsed().as_micros()
        );
    }
    let start = Instant::now();
    reader.seek(seek)?;
    let mut output = io::BufWriter::new(io::stdout().lock());
    let mut frames = 0;
    let mut first = None;
    while frames < limit {
        let Some(block) = reader.next_block()? else {
            break;
        };
        first.get_or_insert_with(|| start.elapsed());
        let take = (block.frames() as u64).min(limit - frames);
        if pcm {
            for v in &block.samples[..take as usize * block.layout.count()] {
                output.write_all(&v.to_le_bytes())?;
            }
        }
        frames += take;
    }
    output.flush()?;
    eprintln!(
        "frames={frames} first_us={} elapsed_us={}",
        first.unwrap_or_default().as_micros(),
        start.elapsed().as_micros()
    );
    Ok(())
}
