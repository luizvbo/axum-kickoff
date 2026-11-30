//! Shared pagination input handling.

pub const DEFAULT_PER_PAGE: usize = 20;
pub const MAX_PER_PAGE: usize = 100;
pub const MAX_PAGE: u32 = 100_000;

/// Resolve optional page parameters into bounded page, page size, and SQL offset.
///
/// The cap prevents arbitrarily large `OFFSET` scans. Cursor pagination is the
/// correct upgrade for large tables, but offset pagination is sufficient for
/// this template's example resources.
pub fn resolve(page: Option<u32>, per_page: Option<u32>) -> (u32, usize, usize) {
    let page = page.unwrap_or(1).clamp(1, MAX_PAGE);
    let per_page = per_page
        .map(|p| (p as usize).clamp(1, MAX_PER_PAGE))
        .unwrap_or(DEFAULT_PER_PAGE);
    let offset = ((page - 1) as usize) * per_page;
    (page, per_page, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_first_page() {
        assert_eq!(resolve(None, None), (1, DEFAULT_PER_PAGE, 0));
    }

    #[test]
    fn clamps_page_and_page_size() {
        assert_eq!(
            resolve(Some(u32::MAX), Some(u32::MAX)),
            (
                MAX_PAGE,
                MAX_PER_PAGE,
                ((MAX_PAGE - 1) as usize) * MAX_PER_PAGE
            )
        );
        assert_eq!(resolve(Some(0), Some(0)), (1, 1, 0));
    }
}
