use std::collections::HashMap;

use velox_protocol::MediaSource;

use crate::{ProbeError, ProbeLimits};

pub const PAGE_SIZE: u64 = 64 * 1024;

struct Page {
    data: Vec<u8>,
    eof: bool,
}

pub(crate) struct Reader<'a> {
    source: &'a dyn MediaSource,
    file_len: u64,
    limits: ProbeLimits,
    pages: HashMap<u64, Page>,
    bytes_read: u64,
    requests: u32,
    truncated: bool,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(
        source: &'a dyn MediaSource,
        limits: &ProbeLimits,
    ) -> Result<Self, ProbeError> {
        Ok(Self {
            source,
            file_len: source.content_length(),
            limits: *limits,
            pages: HashMap::new(),
            bytes_read: 0,
            requests: 0,
            truncated: false,
        })
    }

    pub(crate) fn file_len(&self) -> u64 {
        self.file_len
    }

    pub(crate) fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    pub(crate) fn requests(&self) -> u32 {
        self.requests
    }

    pub(crate) fn was_truncated(&self) -> bool {
        self.truncated
    }

    fn ensure_budget(&self, want: u64) -> Result<(), ProbeError> {
        if self.requests >= self.limits.max_requests {
            return Err(ProbeError::LimitExceeded);
        }
        if self.bytes_read.saturating_add(want) > self.limits.max_bytes {
            return Err(ProbeError::LimitExceeded);
        }
        Ok(())
    }

    async fn ensure_page(&mut self, page_idx: u64) -> Result<(), ProbeError> {
        if self.pages.contains_key(&page_idx) {
            return Ok(());
        }
        let start = page_idx.saturating_mul(PAGE_SIZE);
        if start >= self.file_len {
            self.pages.insert(
                page_idx,
                Page {
                    data: Vec::new(),
                    eof: true,
                },
            );
            return Ok(());
        }
        let want = (self.file_len - start).min(PAGE_SIZE) as usize;
        let mut data = Vec::with_capacity(want);
        let mut eof = false;
        while data.len() < want {
            let remaining = (want - data.len()) as u64;
            self.ensure_budget(remaining)?;
            let offset = start + data.len() as u64;
            let chunk = self
                .source
                .read_at(offset, remaining as usize)
                .await
                .map_err(ProbeError::Source)?;
            self.requests = self.requests.saturating_add(1);
            self.bytes_read = self.bytes_read.saturating_add(chunk.len() as u64);
            if chunk.is_empty() {
                eof = true;
                self.truncated = true;
                break;
            }
            let take = chunk.len().min(remaining as usize);
            data.extend_from_slice(&chunk[..take]);
            if take < chunk.len() {
                // The source returned more than requested; keep within bounds.
                eof = true;
                self.truncated = true;
                break;
            }
        }
        if data.len() < want {
            eof = true;
            self.truncated = true;
        }
        self.pages.insert(page_idx, Page { data, eof });
        Ok(())
    }

    /// Up to `len` bytes at `offset` out of what has already been read, never
    /// asking the source for more. Shorter, or empty, where it was not read.
    pub(crate) fn cached(&self, offset: u64, len: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut pos = offset;
        while out.len() < len {
            let in_page = (pos % PAGE_SIZE) as usize;
            let Some(page) = self.pages.get(&(pos / PAGE_SIZE)) else {
                break;
            };
            let Some(rest) = page.data.get(in_page..).filter(|rest| !rest.is_empty()) else {
                break;
            };
            let take = rest.len().min(len - out.len());
            out.extend_from_slice(&rest[..take]);
            pos = pos.saturating_add(take as u64);
        }
        out
    }

    /// Read up to `len` bytes at `offset`. The returned vector is shorter when
    /// the file ends early. Never allocates based on an untrusted declared size:
    /// callers pass bounded lengths and this method is also guarded.
    pub(crate) async fn read_range(
        &mut self,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, ProbeError> {
        if len == 0 || offset >= self.file_len {
            if offset < self.file_len && len > 0 {
                self.truncated = true;
            }
            return Ok(Vec::new());
        }
        if len > 16 * 1024 * 1024 || len as u64 > self.limits.max_bytes {
            return Err(ProbeError::LimitExceeded);
        }
        let max_len = (self.file_len - offset).min(len as u64) as usize;
        let end = offset + max_len as u64;
        let mut out = Vec::with_capacity(max_len);
        let mut pos = offset;
        while pos < end {
            let page_idx = pos / PAGE_SIZE;
            let in_page = (pos % PAGE_SIZE) as usize;
            self.ensure_page(page_idx).await?;
            let Some(page) = self.pages.get(&page_idx) else {
                break;
            };
            if in_page >= page.data.len() {
                // A short page means the source ended before its declared size.
                self.truncated = true;
                break;
            }
            let avail = (page.data.len() - in_page).min((end - pos) as usize);
            if avail == 0 {
                break;
            }
            out.extend_from_slice(&page.data[in_page..in_page + avail]);
            pos += avail as u64;
            if page.eof && in_page + avail == page.data.len() && pos < end {
                self.truncated = true;
                break;
            }
        }
        Ok(out)
    }
}
