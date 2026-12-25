use std::io;
use std::io::Read;

/// Download a file from the given URL and return the data.
pub fn download(url: impl AsRef<str>) -> io::Result<Vec<u8>> {
    let resp = ureq::get(url.as_ref())
        .config()
        .timeout_connect(Some(std::time::Duration::from_secs(10)))
        .build()
        .call()
        .map_err(io::Error::other)?;
    let mut data = Vec::new();
    resp.into_body().into_reader().read_to_end(&mut data)?;
    Ok(data)
}
