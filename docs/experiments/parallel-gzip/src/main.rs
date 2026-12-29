//! gz-eval DECODER THREADS FILE: decodes a gzip file and says how long it took,
//! how much came out, its CRC-32 and the peak memory.
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::time::Instant;

struct Count {
    bytes: u64,
    crc: crc32fast::Hasher,
}

impl Write for Count {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.bytes += data.len() as u64;
        self.crc.update(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (decoder, threads, path) = (&args[0], args[1].parse::<usize>().unwrap(), &args[2]);
    let check = std::env::var_os("NOCRC").is_none();
    let started = Instant::now();
    let mut out = Count {
        bytes: 0,
        crc: crc32fast::Hasher::new(),
    };
    struct Sink<'a>(&'a mut Count, bool);
    impl Write for Sink<'_> {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.1 {
                self.0.write(data)
            } else {
                self.0.bytes += data.len() as u64;
                Ok(data.len())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut sink = Sink(&mut out, check);
    let pull = |reader: &mut dyn Read, sink: &mut Sink| -> Result<(), String> {
        let mut buffer = vec![0; 256 * 1024];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(n) => sink.write_all(&buffer[..n]).map_err(|e| e.to_string())?,
                Err(e) => return Err(e.to_string()),
            }
        }
    };
    let result: Result<(), String> = match decoder.as_str() {
        "zlib-rs" => {
            let file = BufReader::with_capacity(128 * 1024, File::open(path).unwrap());
            let mut reader = flate2::bufread::MultiGzDecoder::new(file);
            pull(&mut reader, &mut sink)
        }
        "rapidgzip-core" => (|| {
            let mut builder = rapidgzip_core::Decoder::builder().decoder_threads(threads);
            if let Some(kib) = std::env::var("CHUNK_KIB")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
            {
                builder = builder.compressed_chunk_size(kib << 10);
            }
            if let Some(count) = std::env::var("INFLIGHT")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
            {
                builder = builder.in_flight_chunks(count);
            }
            let decoder = builder.build().map_err(|e| e.to_string())?;
            let mut reader = decoder.open(path).map_err(|e| e.to_string())?;
            pull(&mut reader, &mut sink)?;
            reader.finish().map(|_| ()).map_err(|e| e.to_string())
        })(),
        other => Err(format!("unknown decoder {other}")),
    };
    let seconds = started.elapsed().as_secs_f64();
    let bytes = out.bytes;
    let crc = out.crc.finalize();
    println!(
        "{decoder} {threads} {seconds:.3} s {bytes} bytes crc {crc:08x} peak {} MB {}",
        peak() / (1 << 20),
        result.map_or_else(|e| format!("error: {e}"), |()| "ok".into())
    );
}

#[cfg(windows)]
fn peak() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: the structure is plain integers, and the call is given its size.
    unsafe {
        let mut memory: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut memory,
            size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        );
        memory.PeakWorkingSetSize as u64
    }
}

#[cfg(not(windows))]
fn peak() -> u64 {
    // Linux only; elsewhere the peak reads as nothing.
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
    let kib = line.and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok());
    kib.unwrap_or(0) * 1024
}
