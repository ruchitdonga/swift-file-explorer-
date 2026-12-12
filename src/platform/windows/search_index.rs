//! Windows Search index queries over OLE DB (`Search.CollatorDSO`).
//!
//! Only used when the folder is inside the indexer's crawl scope; otherwise
//! `query` returns `None` and content search falls back to grep. The index
//! only hands back candidate paths: the caller still greps them to find
//! the matching lines, and skips cloud online-only files.

use crate::jobs::Cancel;
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Search::{
    CSearchManager, DBACCESSOR_ROWDATA, DBBINDING, DBMEMOWNER_CLIENTOWNED, DBPARAMIO_NOTPARAM,
    DBPART_LENGTH, DBPART_STATUS, DBPART_VALUE, DBSTATUS_S_OK, DBTYPE_WSTR, HACCESSOR, IAccessor,
    ICommand, ICommandText, IDBCreateCommand, IDBCreateSession, IDBInitialize, IDataInitialize,
    IRowset, ISearchManager, MSDAINITIALIZE,
};
use windows::core::{GUID, HSTRING, IUnknown, Interface};

/// DBGUID_DEFAULT: let the provider pick its SQL dialect.
const DBGUID_DEFAULT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);
const CONN: &str = "Provider=Search.CollatorDSO;Extended Properties='Application=Windows';";
/// Longest path we read back, in UTF-16 units (long paths included).
const MAX_CHARS: usize = 32_768;
const MAX_RESULTS: usize = 20_000;

/// Paths under `root` whose indexed contents contain `text`, or `None`
/// when the folder isn't indexed or the index is unavailable.
pub fn query(root: &Path, text: &str, cancel: &Cancel) -> Option<Vec<PathBuf>> {
    let scope = scope_of(root);
    let text = contains_literal(text)?;
    crate::platform::com_init();
    // SAFETY: plain COM calls on interfaces we own; every out-pointer is
    // a local that outlives the call.
    unsafe { run(&scope, &text, cancel).ok().flatten() }
}

/// `C:\Users\me` from a path that may carry the `\\?\` prefix.
fn scope_of(root: &Path) -> String {
    let s = root.to_string_lossy();
    let s = s
        .strip_prefix(r"\\?\UNC\")
        .map(|r| format!(r"\\{r}"))
        .unwrap_or_else(|| s.strip_prefix(r"\\?\").unwrap_or(&s).to_string());
    s.trim_end_matches('\\').to_string()
}

/// The search text as a quoted CONTAINS phrase, safe inside a SQL string.
/// `None` when nothing searchable is left.
fn contains_literal(text: &str) -> Option<String> {
    let t: String = text
        .chars()
        .filter(|c| *c != '"' && !c.is_control())
        .collect::<String>()
        .replace('\'', "''");
    let t = t.trim();
    if t.is_empty() {
        None
    } else {
        Some(format!("\"{t}\""))
    }
}

/// The SQL sent to the indexer.
fn build_sql(scope: &str, phrase: &str) -> String {
    let scope = scope.replace('\'', "''");
    format!(
        "SELECT TOP {MAX_RESULTS} System.ItemPathDisplay FROM SystemIndex \
         WHERE SCOPE='file:{scope}' AND CONTAINS(*,'{phrase}')"
    )
}

unsafe fn run(
    scope: &str,
    phrase: &str,
    cancel: &Cancel,
) -> windows::core::Result<Option<Vec<PathBuf>>> {
    unsafe {
        // Is the folder indexed at all? If not, grep is the only honest answer.
        let mgr: ISearchManager = CoCreateInstance(&CSearchManager, None, CLSCTX_INPROC_SERVER)?;
        let catalog = mgr.GetCatalog(&HSTRING::from("SystemIndex"))?;
        let crawl = catalog.GetCrawlScopeManager()?;
        let url = HSTRING::from(format!("file:///{}", scope.replace('\\', "/")));
        if !crawl.IncludedInCrawlScope(&url)?.as_bool() {
            return Ok(None);
        }

        let init: IDataInitialize = CoCreateInstance(&MSDAINITIALIZE, None, CLSCTX_INPROC_SERVER)?;
        let mut ds: Option<IUnknown> = None;
        init.GetDataSource(
            None,
            CLSCTX_INPROC_SERVER.0,
            &HSTRING::from(CONN),
            &IDBInitialize::IID,
            &mut ds,
        )?;
        let Some(ds) = ds else { return Ok(None) };
        let dbinit: IDBInitialize = ds.cast()?;
        dbinit.Initialize()?;
        let sess: IDBCreateSession = ds.cast()?;
        let cc: IDBCreateCommand = sess.CreateSession(None, &IDBCreateCommand::IID)?.cast()?;
        let cmd: ICommandText = cc.CreateCommand(None, &ICommandText::IID)?.cast()?;
        cmd.SetCommandText(&DBGUID_DEFAULT, &HSTRING::from(build_sql(scope, phrase)))?;
        let mut rs: Option<IUnknown> = None;
        cmd.cast::<ICommand>()?
            .Execute(None, &IRowset::IID, None, None, Some(&mut rs))?;
        let Some(rs) = rs else {
            return Ok(Some(Vec::new()));
        };
        let rowset: IRowset = rs.cast()?;
        let acc: IAccessor = rowset.cast()?;

        // Row layout: [status u32][pad][length usize][value: MAX_CHARS u16].
        let ob_status = 0usize;
        let ob_len = 8usize;
        let ob_value = 16usize;
        let row_size = ob_value + MAX_CHARS * 2;
        let binding = DBBINDING {
            iOrdinal: 1,
            obValue: ob_value,
            obLength: ob_len,
            obStatus: ob_status,
            dwPart: (DBPART_VALUE.0 | DBPART_LENGTH.0 | DBPART_STATUS.0) as u32,
            dwMemOwner: DBMEMOWNER_CLIENTOWNED.0 as u32,
            eParamIO: DBPARAMIO_NOTPARAM.0 as u32,
            cbMaxLen: MAX_CHARS * 2,
            wType: DBTYPE_WSTR.0 as u16,
            ..Default::default()
        };
        let mut hacc = HACCESSOR::default();
        acc.CreateAccessor(
            DBACCESSOR_ROWDATA.0 as u32,
            1,
            &binding,
            row_size,
            &mut hacc,
            None,
        )?;

        let mut buf = vec![0u8; row_size];
        let mut out = Vec::new();
        'rows: loop {
            if cancel.is_cancelled() {
                break;
            }
            let mut rows = [0usize; 64];
            let mut got = 0usize;
            // HROW** in: point it at our array so the provider fills it
            // instead of allocating one.
            let mut prow: *mut usize = rows.as_mut_ptr();
            let hr = (Interface::vtable(&rowset).GetNextRows)(
                rowset.as_raw(),
                0,
                0,
                rows.len() as isize,
                &mut got,
                &mut prow,
            );
            // DB_S_ENDOFROWSET is a success code: `got` says how many arrived.
            if hr.is_err() || got == 0 {
                break;
            }
            let handles = std::slice::from_raw_parts(prow as *const usize, got);
            for &h in handles {
                buf.fill(0);
                if rowset.GetData(h, hacc, buf.as_mut_ptr().cast()).is_ok() {
                    let status = u32::from_ne_bytes(
                        buf[ob_status..ob_status + 4]
                            .try_into()
                            .unwrap_or([1, 0, 0, 0]),
                    );
                    let len =
                        usize::from_ne_bytes(buf[ob_len..ob_len + 8].try_into().unwrap_or([0; 8]));
                    if status == DBSTATUS_S_OK.0 as u32 {
                        let n = (len / 2).min(MAX_CHARS);
                        let wide: Vec<u16> = buf[ob_value..ob_value + n * 2]
                            .chunks_exact(2)
                            .map(|c| u16::from_ne_bytes([c[0], c[1]]))
                            .collect();
                        out.push(PathBuf::from(String::from_utf16_lossy(&wide)));
                    }
                }
                if out.len() >= MAX_RESULTS {
                    let _ = rowset.ReleaseRows(
                        got,
                        prow,
                        std::ptr::null(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    );
                    break 'rows;
                }
            }
            let _ = rowset.ReleaseRows(
                got,
                prow,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if prow != rows.as_mut_ptr() {
                windows::Win32::System::Com::CoTaskMemFree(Some(prow as *const _));
            }
        }
        let _ = acc.ReleaseAccessor(hacc, None);
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_is_escaped() {
        assert_eq!(scope_of(Path::new(r"\\?\C:\Users\me\")), r"C:\Users\me");
        assert_eq!(scope_of(Path::new(r"\\?\UNC\srv\share")), r"\\srv\share");
        assert_eq!(
            contains_literal(r#"it's "x""#).as_deref(),
            Some(r#""it''s x""#)
        );
        assert_eq!(contains_literal("\"\""), None);
        let sql = build_sql(r"C:\O'Brien", "\"a\"");
        assert!(sql.contains(r"SCOPE='file:C:\O''Brien'"));
    }
}
