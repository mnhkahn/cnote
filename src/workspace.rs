//! Local workspaces and Cocoa shortcuts that work while WKWebView owns focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Workspace {
    Notes,
    Text,
    Diff,
    Csv,
    Trello,
    OneDrive,
    Reminders,
}
impl Workspace {
    pub const ALL: [Self; 7] = [
        Self::Notes,
        Self::Text,
        Self::Diff,
        Self::Csv,
        Self::Trello,
        Self::OneDrive,
        Self::Reminders,
    ];
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Notes => "笔记",
            Self::Text => "文本",
            Self::Diff => "Diff",
            Self::Csv => "CSV",
            Self::Trello => "作业",
            Self::OneDrive => "OneDrive",
            Self::Reminders => "提醒",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Notes => "journal-text",
            Self::Text => "code-slash",
            Self::Diff => "file-diff",
            Self::Csv => "table",
            Self::Trello => "calendar-check",
            Self::OneDrive => "cloud",
            Self::Reminders => "bell",
        }
    }
    /// Public website entry points. URLs only select a workspace.
    pub fn from_url(value: &str) -> Option<Self> {
        if value.len() > 128 {
            return None;
        }
        let url = url::Url::parse(value).ok()?;
        if url.scheme() != "cnote"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        match (url.host_str()?, url.path().trim_end_matches('/')) {
            ("open", "") => Some(Self::Notes),
            ("tool", "/text") => Some(Self::Text),
            ("tool", "/diff") => Some(Self::Diff),
            ("tool", "/csv") => Some(Self::Csv),
            ("tool", "/trello") => Some(Self::Trello),
            ("tool", "/onedrive") => Some(Self::OneDrive),
            ("tool", "/reminders") => Some(Self::Reminders),
            _ => None,
        }
    }
    pub fn from_message(message: &str) -> Option<Self> {
        if message.len() > 128 {
            return None;
        }
        let value: serde_json::Value = serde_json::from_str(message).ok()?;
        if value["type"] != "workspace" {
            return None;
        }
        let index = usize::try_from(value["index"].as_u64()?).ok()?;
        Self::ALL.get(index).copied()
    }
}
pub const SHORTCUT_SCRIPT: &str = include_str!("../editor/workspace.js");
fn native_view(view: &wry::WebView) -> *mut std::ffi::c_void {
    use wry::WebViewExtMacOS;
    &*view.webview() as *const _ as *mut std::ffi::c_void
}
unsafe extern "C" {
    fn cnote_web_host_attach(
        view: *mut std::ffi::c_void,
        context: *mut std::ffi::c_void,
        event: extern "C" fn(*mut std::ffi::c_void, i32),
        release: extern "C" fn(*mut std::ffi::c_void),
    ) -> i32;
    fn cnote_web_host_close(view: *mut std::ffi::c_void) -> i32;
    fn cnote_web_host_cancel_close(view: *mut std::ffi::c_void);
}
extern "C" fn host_event(context: *mut std::ffi::c_void, event: i32) {
    let sender = unsafe { &*context.cast::<async_channel::Sender<String>>() };
    let message = if event == 0 {
        r#"{"type":"refresh_workspace"}"#
    } else {
        r#"{"type":"native_close"}"#
    };
    let _ = sender.try_send(message.into());
}
extern "C" fn release_host(context: *mut std::ffi::c_void) {
    unsafe {
        drop(Box::from_raw(
            context.cast::<async_channel::Sender<String>>(),
        ));
    }
}
pub fn attach_web_host(
    view: &wry::WebView,
    sender: async_channel::Sender<String>,
) -> anyhow::Result<()> {
    let context = Box::into_raw(Box::new(sender));
    if unsafe { cnote_web_host_attach(native_view(view), context.cast(), host_event, release_host) }
        == 0
    {
        release_host(context.cast());
        anyhow::bail!("无法安装网页刷新与退出保护");
    }
    Ok(())
}
pub fn close_web_host(view: &wry::WebView) -> bool {
    unsafe { cnote_web_host_close(native_view(view)) != 0 }
}
pub fn cancel_web_host_close(view: &wry::WebView) {
    unsafe {
        cnote_web_host_cancel_close(native_view(view));
    }
}
pub fn copy_files(paths: &[serde_json::Value]) -> anyhow::Result<()> {
    let json = std::ffi::CString::new(serde_json::to_string(paths)?)?;
    unsafe extern "C" {
        fn cnote_copy_files(json: *const std::ffi::c_char) -> i32;
    }
    anyhow::ensure!(
        unsafe { cnote_copy_files(json.as_ptr()) } != 0,
        "文件已下载，但无法写入剪贴板"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_image_data_is_bounded_and_local_urls_are_rejected() {
        assert_eq!(
            image_bytes("data:image/png;base64,aGVsbG8=").unwrap(),
            b"hello"
        );
        for source in [
            "data:image/png;base64,",
            "data:image/png;base64,invalid!",
            "data:image/png,hello",
            "file:///tmp/image.png",
            "http://example.com/image.png",
        ] {
            assert!(image_bytes(source).is_err(), "{source}");
        }
    }
    #[test]
    fn shortcuts_map_to_local_workspaces() {
        for page in Workspace::ALL {
            assert_eq!(
                Workspace::from_message(&format!(
                    r#"{{"type":"workspace","index":{}}}"#,
                    page.index()
                )),
                Some(page)
            );
        }
    }
    #[test]
    fn website_urls_select_all_workspaces() {
        for (url, page) in [
            ("cnote://open", Workspace::Notes),
            ("cnote://tool/text", Workspace::Text),
            ("cnote://tool/diff", Workspace::Diff),
            ("cnote://tool/csv", Workspace::Csv),
            ("cnote://tool/trello", Workspace::Trello),
            ("cnote://tool/onedrive", Workspace::OneDrive),
            ("cnote://tool/reminders", Workspace::Reminders),
        ] {
            assert_eq!(Workspace::from_url(url), Some(page));
            assert_eq!(Workspace::from_url(&format!("{url}/")), Some(page));
        }
    }
    #[test]
    fn website_urls_reject_unknown_routes_and_parameters() {
        for url in [
            "https://tool/text",
            "cnote://tool/delete",
            "cnote://open/note",
            "cnote://tool/text?content=overwrite",
            "cnote://tool/text#fragment",
            "cnote://user@tool/text",
            "cnote://tool:123/text",
            "cnote:///tool/text",
            "invalid",
        ] {
            assert_eq!(Workspace::from_url(url), None, "{url}");
        }
    }
    #[test]
    fn remote_ipc_cannot_issue_notebook_commands() {
        for message in [
            r#"{"type":"change","html":"overwrite"}"#,
            r#"{"type":"logout"}"#,
            r#"{"type":"delete","id":"private"}"#,
            r#"{"type":"workspace","index":-1}"#,
            r#"{"type":"workspace","index":7}"#,
            r#"{"type":"workspace","index":"1"}"#,
            "invalid",
        ] {
            assert_eq!(Workspace::from_message(message), None);
        }
    }
}

static SHORTCUTS: std::sync::OnceLock<async_channel::Sender<Workspace>> =
    std::sync::OnceLock::new();
type ImageSaveResult = anyhow::Result<Option<std::path::PathBuf>>;
extern "C" fn image_save_selected(
    context: *mut std::ffi::c_void,
    status: std::ffi::c_int,
    path: *const std::ffi::c_char,
) {
    // Native code calls exactly once for every accepted request. Copy the path
    // while its NSURL is still alive; no Cocoa object crosses threads.
    let sender = unsafe { Box::from_raw(context.cast::<async_channel::Sender<ImageSaveResult>>()) };
    let result = match status {
        1 if !path.is_null() => {
            use std::os::unix::ffi::OsStrExt;
            let path = unsafe { std::ffi::CStr::from_ptr(path) };
            Ok(Some(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(
                path.to_bytes(),
            ))))
        }
        0 => Ok(None),
        _ => Err(anyhow::anyhow!("保存窗口异常关闭，请重新选择下载")),
    };
    let _ = sender.try_send(result);
}
/// Must be called on the Cocoa main thread, like other workspace UI adapters.
pub fn prompt_image_save(
    directory: &std::path::Path,
    name: &str,
) -> async_channel::Receiver<ImageSaveResult> {
    let (sender, receiver) = async_channel::bounded(1);
    let result: anyhow::Result<()> = (|| {
        let directory = std::ffi::CString::new(
            directory
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("保存目录格式无效"))?,
        )?;
        let name = std::ffi::CString::new(name)?;
        let context = Box::into_raw(Box::new(sender.clone()));
        let accepted = unsafe {
            cnote_image_save_prompt(
                directory.as_ptr(),
                name.as_ptr(),
                context.cast(),
                image_save_selected,
            )
        };
        if accepted == 0 {
            unsafe {
                drop(Box::from_raw(context));
            }
            anyhow::bail!("无法打开保存窗口：请先关闭已有对话框并重试");
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = sender.try_send(Err(error));
    }
    receiver
}
unsafe extern "C" {
    fn cnote_image_share(
        path: *const std::ffi::c_char,
        context: *mut std::ffi::c_void,
        callback: extern "C" fn(*mut std::ffi::c_void, std::ffi::c_int),
    ) -> std::ffi::c_int;
    fn cnote_image_save_prompt(
        directory: *const std::ffi::c_char,
        name: *const std::ffi::c_char,
        context: *mut std::ffi::c_void,
        callback: extern "C" fn(*mut std::ffi::c_void, std::ffi::c_int, *const std::ffi::c_char),
    ) -> std::ffi::c_int;
    fn cnote_copy_image(
        bytes: *const u8,
        length: usize,
        html: *const std::ffi::c_char,
    ) -> std::ffi::c_int;
    fn cnote_workspace_install(callback: extern "C" fn(u32)) -> std::ffi::c_int;
    fn cnote_workspace_test_key(index: u32);
    fn cnote_workspace_show_more_menu();
    fn cnote_workspace_test_more_menu();
    fn cnote_workspace_test_settings();
    fn cnote_workspace_open_settings(
        current: u64,
        intervals: *const u64,
        count: usize,
        authenticated: std::ffi::c_int,
        account: *const std::ffi::c_char,
        ai_url: *const std::ffi::c_char,
        ai_model: *const std::ffi::c_char,
        ai_has_token: std::ffi::c_int,
        context: *mut std::ffi::c_void,
        logout_callback: extern "C" fn(*mut std::ffi::c_void),
        save_ai_callback: extern "C" fn(
            *mut std::ffi::c_void,
            *const std::ffi::c_char,
            *const std::ffi::c_char,
            *const std::ffi::c_char,
            *mut std::ffi::c_char,
            usize,
        ) -> std::ffi::c_int,
        fetch_models_callback: extern "C" fn(
            *const std::ffi::c_char,
            *const std::ffi::c_char,
            *mut *mut std::ffi::c_char,
            *mut std::ffi::c_char,
            usize,
        ) -> std::ffi::c_int,
        free_string_callback: extern "C" fn(*mut std::ffi::c_char),
        callback: extern "C" fn(*mut std::ffi::c_void, u64),
    ) -> std::ffi::c_int;
    fn cnote_workspace_test_navigation(index: u32, shift: std::ffi::c_int);
}
type ImageShareResult = anyhow::Result<bool>;

extern "C" fn image_share_finished(context: *mut std::ffi::c_void, status: std::ffi::c_int) {
    let sender =
        unsafe { Box::from_raw(context.cast::<async_channel::Sender<ImageShareResult>>()) };
    let result = match status {
        1 => Ok(true),
        0 => Ok(false),
        _ => Err(anyhow::anyhow!("系统分享未能完成，请重试")),
    };
    let _ = sender.try_send(result);
}

/// Must be called on the Cocoa main thread. Keep the file available until the result arrives.
pub fn share_image(
    path: &std::path::Path,
) -> anyhow::Result<async_channel::Receiver<ImageShareResult>> {
    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
    let (sender, receiver) = async_channel::bounded(1);
    let context = Box::into_raw(Box::new(sender));
    let accepted =
        unsafe { cnote_image_share(path.as_ptr(), context.cast(), image_share_finished) };
    if accepted == 0 {
        unsafe { drop(Box::from_raw(context)) };
        anyhow::bail!("无法打开系统分享面板，请重试");
    }
    Ok(receiver)
}

pub fn copy_image(bytes: &[u8], html: &str) -> anyhow::Result<()> {
    let html = std::ffi::CString::new(html)?;
    anyhow::ensure!(
        unsafe { cnote_copy_image(bytes.as_ptr(), bytes.len(), html.as_ptr()) } != 0,
        "无法解码图片或写入系统剪贴板"
    );
    Ok(())
}

/// Download off the UI thread. Both embedded images and HTTPS images use the same clipboard path.
pub fn image_bytes(source: &str) -> anyhow::Result<Vec<u8>> {
    use base64::Engine;
    use std::io::Read;
    const LIMIT: usize = 20 * 1024 * 1024;
    if source.starts_with("data:image/") {
        let (header, data) = source
            .split_once(',')
            .ok_or_else(|| anyhow::anyhow!("图片数据格式错误"))?;
        anyhow::ensure!(
            header.ends_with(";base64") && data.len() <= LIMIT * 4 / 3 + 4,
            "图片数据格式错误或超过 20 MB"
        );
        let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
        anyhow::ensure!(
            !bytes.is_empty() && bytes.len() <= LIMIT,
            "图片为空或超过 20 MB"
        );
        return Ok(bytes);
    }
    let url = url::Url::parse(source)?;
    anyhow::ensure!(url.scheme() == "https", "图片地址必须使用 HTTPS");
    let response = reqwest::blocking::Client::builder()
        .https_only(true)
        .timeout(std::time::Duration::from_secs(20))
        .build()?
        .get(url)
        .send()?
        .error_for_status()?;
    let mut bytes = Vec::new();
    response.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        !bytes.is_empty() && bytes.len() <= LIMIT,
        "图片为空或超过 20 MB"
    );
    Ok(bytes)
}
extern "C" fn shortcut(index: u32) {
    if let Some(page) = Workspace::ALL.get(index as usize)
        && let Some(tx) = SHORTCUTS.get()
    {
        let _ = tx.try_send(*page);
    }
}
pub fn install_shortcuts(tx: async_channel::Sender<Workspace>) {
    let _ = SHORTCUTS.set(tx);
    // Installed on the Cocoa main thread after creating the main window.
    if unsafe { cnote_workspace_install(shortcut) } == 0 {
        eprintln!("CNote: 原生工作区快捷键安装失败");
    }
}
/// Schedule a native popup outside GPUI’s update to allow menu action dispatch.
pub fn show_more_menu() {
    unsafe { cnote_workspace_show_more_menu() };
}

pub fn test_more_menu() {
    unsafe { cnote_workspace_test_more_menu() };
}
pub fn test_settings() {
    unsafe { cnote_workspace_test_settings() };
}

pub fn open_settings(
    current: u64,
    authenticated: bool,
    account: &str,
    tx: std::sync::mpsc::Sender<crate::engine::Command>,
) {
    use crate::engine::{Command, TRELLO_REFRESH_INTERVALS};
    use std::ffi::{CStr, CString, c_char};

    type Sender = std::sync::mpsc::Sender<Command>;
    extern "C" fn logout(context: *mut std::ffi::c_void) {
        let tx = unsafe { &*context.cast::<Sender>() };
        let _ = tx.send(Command::Web(serde_json::json!({"type":"logout"})));
    }
    extern "C" fn save_ai(
        _context: *mut std::ffi::c_void,
        ai_url: *const c_char,
        ai_token: *const c_char,
        ai_model: *const c_char,
        err_buf: *mut c_char,
        err_len: usize,
    ) -> std::ffi::c_int {
        let url = if ai_url.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ai_url) }
                .to_string_lossy()
                .trim()
                .to_owned()
        };
        let token = if ai_token.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ai_token) }
                .to_string_lossy()
                .trim()
                .to_owned()
        };
        let model = if ai_model.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ai_model) }
                .to_string_lossy()
                .trim()
                .to_owned()
        };
        let result = if url.is_empty() && token.is_empty() && model.is_empty() {
            crate::homework::clear_ai_config()
        } else {
            crate::homework::verify_ai_config(&url, &token, &model)
                .and_then(|()| crate::homework::save_ai_config(&url, &token, &model))
        };
        match result {
            Ok(_) => 1,
            Err(err) => {
                if !err_buf.is_null() && err_len > 1 {
                    let msg = err.to_string();
                    let bytes = msg.as_bytes();
                    let max_copy = err_len - 1;
                    let mut copy_len = bytes.len().min(max_copy);
                    while copy_len > 0 && !msg.is_char_boundary(copy_len) {
                        copy_len -= 1;
                    }
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            bytes.as_ptr(),
                            err_buf.cast::<u8>(),
                            copy_len,
                        );
                        *err_buf.add(copy_len) = 0;
                    }
                }
                0
            }
        }
    }
    fn write_c_err(err_buf: *mut c_char, err_len: usize, msg: &str) {
        if err_buf.is_null() || err_len <= 1 {
            return;
        }
        let bytes = msg.as_bytes();
        let max_copy = err_len - 1;
        let mut copy_len = bytes.len().min(max_copy);
        while copy_len > 0 && !msg.is_char_boundary(copy_len) {
            copy_len -= 1;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), err_buf.cast::<u8>(), copy_len);
            *err_buf.add(copy_len) = 0;
        }
    }
    extern "C" fn fetch_models(
        ai_url: *const c_char,
        ai_token: *const c_char,
        out_models: *mut *mut c_char,
        err_buf: *mut c_char,
        err_len: usize,
    ) -> std::ffi::c_int {
        let url = if ai_url.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ai_url) }
                .to_string_lossy()
                .trim()
                .to_owned()
        };
        let token = if ai_token.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ai_token) }
                .to_string_lossy()
                .trim()
                .to_owned()
        };
        match crate::homework::fetch_models(&url, &token) {
            Ok(models) => {
                let joined = models.join("\n");
                match CString::new(joined) {
                    Ok(cstr) => {
                        if !out_models.is_null() {
                            unsafe { *out_models = cstr.into_raw() };
                        }
                        1
                    }
                    Err(_) => {
                        write_c_err(err_buf, err_len, "模型列表编码失败");
                        0
                    }
                }
            }
            Err(err) => {
                write_c_err(err_buf, err_len, &err.to_string());
                0
            }
        }
    }
    extern "C" fn free_c_string(ptr: *mut c_char) {
        if !ptr.is_null() {
            unsafe { drop(CString::from_raw(ptr)) };
        }
    }
    extern "C" fn selected(context: *mut std::ffi::c_void, minutes: u64) {
        let tx = unsafe { Box::from_raw(context.cast::<Sender>()) };
        if TRELLO_REFRESH_INTERVALS.contains(&minutes) {
            let _ = tx.send(Command::Web(
                serde_json::json!({"type":"trello_refresh_interval","minutes":minutes}),
            ));
        }
    }

    let existing = crate::homework::load_ai_config().ok().flatten();
    let account_c = CString::new(account).unwrap_or_default();
    let ai_url =
        CString::new(existing.as_ref().map(|c| c.url.as_str()).unwrap_or("")).unwrap_or_default();
    let ai_model =
        CString::new(existing.as_ref().map(|c| c.model.as_str()).unwrap_or("")).unwrap_or_default();
    let ai_has_token = i32::from(existing.as_ref().is_some_and(|c| !c.token.is_empty()));

    let context = Box::into_raw(Box::new(tx));
    let accepted = unsafe {
        cnote_workspace_open_settings(
            current,
            TRELLO_REFRESH_INTERVALS.as_ptr(),
            TRELLO_REFRESH_INTERVALS.len(),
            i32::from(authenticated),
            account_c.as_ptr(),
            ai_url.as_ptr(),
            ai_model.as_ptr(),
            ai_has_token,
            context.cast(),
            logout,
            save_ai,
            fetch_models,
            free_c_string,
            selected,
        )
    };
    if accepted == 0 {
        unsafe { drop(Box::from_raw(context)) };
    }
}

pub fn test_key(page: Workspace) {
    unsafe {
        cnote_workspace_test_key(page.index() as u32);
    }
}

pub fn test_navigation(index: u32, shift: bool) {
    unsafe {
        cnote_workspace_test_navigation(index, i32::from(shift));
    }
}

pub fn smoke_script(page: Workspace) -> String {
    let (ready, action, result) = match page {
        Workspace::Text => (
            "document.querySelector('#tool-text-editor .ace_text-input')",
            "ace.edit('tool-text-editor').setValue('{\"id\":9007199254740993123}',-1);document.querySelector('[data-text-op=\"format\"]').click();",
            "cnoteTools.state.text.includes('\\n')&&cnoteTools.state.text.includes('9007199254740993123')",
        ),
        Workspace::Diff => (
            "document.querySelector('#tool-diff-right .ace_text-input')",
            "ace.edit('tool-diff-left').setValue('same\\nold\\n',-1);ace.edit('tool-diff-right').setValue('same\\nnew\\n',-1);document.getElementById('diff-run').click();",
            "document.getElementById('diff-count').textContent==='+1 / −1'",
        ),
        Workspace::Csv => (
            "cnoteTools.workspace===3&&!document.getElementById('local-tools').inert",
            "document.getElementById('table-input').value='name,n\\nx,10\\ny,2';document.getElementById('table-import').click();",
            "cnoteTools.state.rows.length===3&&cnoteTools.state.rows[1][0]==='x'",
        ),
        Workspace::Trello => (
            "window.cnoteTrello",
            "",
            "!document.getElementById('trello-tool').hidden",
        ),
        Workspace::OneDrive => (
            "window.cnoteDrive",
            "",
            "!document.getElementById('drive-tool').hidden",
        ),
        Workspace::Reminders => (
            "window.cnoteReminders",
            "",
            "!document.getElementById('reminders-tool').hidden",
        ),
        Workspace::Notes => return String::new(),
    };
    format!(
        r#"(()=>{{let attempts=0;const fail=message=>window.ipc.postMessage(JSON.stringify({{type:'native_tool_smoke',index:{index},error:String(message)}}));const done=()=>window.ipc.postMessage(JSON.stringify({{type:'native_tool_smoke',index:{index}}}));function wait(){{try{{if(!window.cnoteTools||!({ready})){{if(++attempts<200)return setTimeout(wait,25);throw Error('工具初始化超时');}}{action}attempts=0;function poll(){{if({result})return done();if(++attempts<200)return setTimeout(poll,25);fail(document.getElementById('tool-status').textContent);}}poll();}}catch(e){{fail(e.message);}}}}wait();}})();"#,
        index = page.index()
    )
}
