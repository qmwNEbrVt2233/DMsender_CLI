use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::RwLock;

use crate::bili::error::{SendError, classify_response};
use crate::bili::wbi::{WbiCache, WbiKeys, sign_params};
use crate::error::{AppError, AppResult};
use crate::model::{
    AccountProfile, AdvPermissionResult, AdvStateData, Credentials, DanmakuReceipt, DanmakuTarget,
    DanmakuTask, PageInfo, VideoInfo,
};
use crate::validate::validate_credentials;

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const CLI_USER_AGENT: &str = concat!("DMsender_CLI/", env!("CARGO_PKG_VERSION"));
const DEFAULT_API_BASE_URL: &str = "https://api.bilibili.com";

/// 统一异步 Future 类型别名（用于 trait 对象与泛型接口）
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 发送弹幕网关抽象（用于依赖注入、测试 Mock 与服务端自定义限流包装）
pub trait DanmakuGateway: Send + Sync {
    fn send_danmaku<'a>(
        &'a self,
        creds: &'a Credentials,
        target: &'a DanmakuTarget,
        dm: &'a DanmakuTask,
    ) -> BoxFuture<'a, Result<DanmakuReceipt, SendError>>;
}

/// B 站 HTTP 客户端配置
#[derive(Debug, Clone)]
pub struct BiliClientConfig {
    pub api_base_url: String,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub proxy_url: Option<String>,
}

impl Default for BiliClientConfig {
    fn default() -> Self {
        Self {
            api_base_url: DEFAULT_API_BASE_URL.to_string(),
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
            proxy_url: None,
        }
    }
}

/// 可在服务端多任务间复用的 B 站 API 客户端（自带连接池、WBI 密钥缓存与 buvid3 缓存）
#[derive(Debug, Clone)]
pub struct BiliClient {
    http: reqwest::Client,
    api_base_url: String,
    wbi_cache: Arc<WbiCache>,
    buvid3_cache: Arc<RwLock<Option<String>>>,
}

impl BiliClient {
    /// 使用默认配置创建客户端
    pub fn new() -> AppResult<Self> {
        Self::with_config(BiliClientConfig::default())
    }

    /// 使用自定义配置创建客户端（支持代理、超时与自定义测试地址）
    pub fn with_config(config: BiliClientConfig) -> AppResult<Self> {
        let mut builder = reqwest::Client::builder()
            .user_agent(BROWSER_USER_AGENT)
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout);

        if let Some(ref proxy_url) = config.proxy_url {
            let proxy = reqwest::Proxy::all(proxy_url)
                .map_err(|e| AppError::InvalidInput(format!("代理地址无效: {e}")))?;
            builder = builder.proxy(proxy);
        }

        let http = builder.build()?;

        Ok(Self {
            http,
            api_base_url: config.api_base_url.trim_end_matches('/').to_string(),
            wbi_cache: Arc::new(WbiCache::new()),
            buvid3_cache: Arc::new(RwLock::new(None)),
        })
    }

    /// 预热或获取 WBI 签名密钥（由缓存自动控制 6 小时刷新周期）
    pub async fn ensure_wbi_keys(&self) -> AppResult<WbiKeys> {
        self.wbi_cache
            .get_or_fetch(&self.http, &self.api_base_url)
            .await
    }

    /// 主动刷新 WBI 密钥缓存
    pub async fn invalidate_wbi_keys(&self) {
        self.wbi_cache.invalidate().await;
    }

    async fn get_or_fetch_buvid3(&self, force_refresh: bool) -> AppResult<String> {
        if !force_refresh {
            let guard = self.buvid3_cache.read().await;
            if let Some(ref val) = *guard {
                return Ok(val.clone());
            }
        }

        let mut guard = self.buvid3_cache.write().await;
        if !force_refresh && let Some(ref val) = *guard {
            return Ok(val.clone());
        }

        let fresh = fetch_buvid3(&self.http, &self.api_base_url).await?;
        *guard = Some(fresh.clone());
        Ok(fresh)
    }

    async fn build_cookie(&self, sessdata: Option<&str>) -> String {
        let cached_buvid3 = self.buvid3_cache.read().await.clone();
        let sess = sessdata.map(str::trim).filter(|s| !s.is_empty());
        match (cached_buvid3, sess) {
            (Some(b3), Some(s)) => format!("buvid3={b3}; SESSDATA={s}"),
            (Some(b3), None) => format!("buvid3={b3}"),
            (None, Some(s)) => format!("SESSDATA={s}"),
            (None, None) => String::new(),
        }
    }

    /// 校验凭据并获取当前登录 B 站账号的基本信息（WebUI 绑定/检查账号使用）
    pub async fn verify_credentials(&self, creds: &Credentials) -> AppResult<AccountProfile> {
        validate_credentials(creds)?;

        #[derive(Deserialize)]
        struct NavResp {
            code: i32,
            #[serde(default)]
            message: String,
            data: Option<NavUserData>,
        }

        #[derive(Deserialize)]
        struct NavUserData {
            #[serde(default, rename = "isLogin")]
            is_login: bool,
            #[serde(default)]
            mid: u64,
            #[serde(default)]
            uname: String,
            #[serde(default)]
            face: String,
            #[serde(default, rename = "vipStatus")]
            vip_status: u8,
        }

        let url = format!("{}/x/web-interface/nav", self.api_base_url);
        let cookie = self.build_cookie(Some(&creds.sessdata)).await;
        let resp = self
            .http
            .get(&url)
            .header(reqwest::header::COOKIE, cookie)
            .header(reqwest::header::REFERER, "https://www.bilibili.com/")
            .send()
            .await?;

        let body: NavResp = parse_json_response(resp).await?;
        if body.code == -101 {
            return Err(AppError::Unauthorized(
                "账号未登录或 SESSDATA 已过期".to_string(),
            ));
        }
        if body.code != 0 {
            return Err(AppError::Upstream {
                code: body.code,
                message: body.message,
            });
        }

        let data = body.data.ok_or_else(|| AppError::Upstream {
            code: -1,
            message: "校验账号接口返回空数据".to_string(),
        })?;
        if !data.is_login {
            return Err(AppError::Unauthorized(
                "账号未登录或 SESSDATA 无效".to_string(),
            ));
        }

        Ok(AccountProfile {
            mid: data.mid,
            uname: data.uname,
            face: data.face,
            vip_status: data.vip_status,
        })
    }

    /// 通过 bvid 查询视频信息（标题与所有分页），可选传入 SESSDATA 以查看私密视频
    pub async fn query_video_info(
        &self,
        bvid: &str,
        sessdata: Option<&str>,
    ) -> AppResult<VideoInfo> {
        #[derive(Deserialize)]
        struct VideoInfoResponse {
            code: i32,
            #[serde(default)]
            message: String,
            data: Option<VideoData>,
        }

        #[derive(Deserialize)]
        struct VideoData {
            title: String,
            pages: Vec<PageInfo>,
        }

        let url = format!("{}/x/web-interface/view", self.api_base_url);
        let sess = sessdata.map(str::trim).filter(|s| !s.is_empty());

        // B 站 view 接口会对无 buvid3 的浏览器 UA 返回 412，默认先使用 CLI UA
        let mut req = self
            .http
            .get(&url)
            .query(&[("bvid", bvid)])
            .header(reqwest::header::USER_AGENT, CLI_USER_AGENT);
        if let Some(s) = sess {
            req = req.header(reqwest::header::COOKIE, format!("SESSDATA={s}"));
        }

        let mut resp = req.send().await?;
        if resp.status() == reqwest::StatusCode::PRECONDITION_FAILED
            && let Ok(buvid3) = self.get_or_fetch_buvid3(false).await
        {
            let cookie = match sess {
                Some(s) => format!("buvid3={buvid3}; SESSDATA={s}"),
                None => format!("buvid3={buvid3}"),
            };
            resp = self
                .http
                .get(&url)
                .query(&[("bvid", bvid)])
                .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
                .header(reqwest::header::REFERER, "https://www.bilibili.com/")
                .header(reqwest::header::COOKIE, cookie)
                .send()
                .await?;

            // 若缓存的 buvid3 失效再次 412，强制刷新一次重试
            if resp.status() == reqwest::StatusCode::PRECONDITION_FAILED
                && let Ok(fresh_b3) = self.get_or_fetch_buvid3(true).await
            {
                let cookie = match sess {
                    Some(s) => format!("buvid3={fresh_b3}; SESSDATA={s}"),
                    None => format!("buvid3={fresh_b3}"),
                };
                resp = self
                    .http
                    .get(&url)
                    .query(&[("bvid", bvid)])
                    .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
                    .header(reqwest::header::REFERER, "https://www.bilibili.com/")
                    .header(reqwest::header::COOKIE, cookie)
                    .send()
                    .await?;
            }
        }

        let body: VideoInfoResponse = parse_json_response(resp).await?;

        if body.code != 0 {
            return match body.code {
                -404 => Err(AppError::NotFound(format!(
                    "视频不存在，bvid={bvid} 可能无效"
                ))),
                -403 => Err(AppError::Forbidden(format!(
                    "没有权限访问该视频，bvid={bvid} 可能是私密视频且未登录或无权查看"
                ))),
                code => Err(AppError::Upstream {
                    code,
                    message: format!("查询视频信息失败，bvid={bvid}: {}", body.message),
                }),
            };
        }

        match body.data {
            Some(data) => Ok(VideoInfo {
                bvid: bvid.to_string(),
                title: data.title,
                pages: data.pages,
            }),
            None => Err(AppError::NotFound(format!(
                "未找到视频信息，bvid={bvid} 返回空数据"
            ))),
        }
    }

    /// 通过 bvid 和分页号获取分页信息与稿件标题
    pub async fn get_page_info(
        &self,
        bvid: &str,
        page: u32,
        sessdata: Option<&str>,
    ) -> AppResult<(PageInfo, String)> {
        let info = self.query_video_info(bvid, sessdata).await?;
        let total_pages = info.pages.len();
        let page_info = info
            .pages
            .into_iter()
            .find(|p| p.page == page)
            .ok_or_else(|| {
                AppError::NotFound(format!(
                    "未找到分页号 {page}，该视频共有 {total_pages} 个分页"
                ))
            })?;
        Ok((page_info, info.title))
    }

    /// 检测高级弹幕（mode=7）发送权限
    pub async fn check_advanced_permission(
        &self,
        creds: &Credentials,
        cid: u64,
    ) -> AdvPermissionResult {
        #[derive(Deserialize)]
        struct AdvStateResponse {
            code: i32,
            data: Option<AdvStateData>,
        }

        let url = format!("{}/x/dm/adv/state", self.api_base_url);
        let cookie = self.build_cookie(Some(&creds.sessdata)).await;

        let resp = match self
            .http
            .get(&url)
            .query(&[("cid", cid.to_string()), ("mode", "sp".to_string())])
            .header(reqwest::header::COOKIE, cookie)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return AdvPermissionResult::Error {
                    message: format!("网络请求失败: {e}"),
                };
            }
        };

        let body: AdvStateResponse = match parse_json_response(resp).await {
            Ok(b) => b,
            Err(e) => {
                return AdvPermissionResult::Error {
                    message: format!("解析响应失败: {e}"),
                };
            }
        };

        match body.code {
            0 => match body.data {
                Some(data) if data.confirm == 1 && data.has_buy => {
                    AdvPermissionResult::Granted { data }
                }
                Some(data) => AdvPermissionResult::Denied { data },
                None => AdvPermissionResult::Error {
                    message: "查询高级弹幕权限返回空数据".to_string(),
                },
            },
            -101 | -102 | -111 | -400 => AdvPermissionResult::NeedReAuth,
            code => AdvPermissionResult::Error {
                message: format!("查询高级弹幕权限失败: code={code}"),
            },
        }
    }

    /// 发送单条弹幕（自动使用并按周期刷新 WBI 签名密钥）
    pub async fn post_danmaku(
        &self,
        creds: &Credentials,
        target: &DanmakuTarget,
        dm: &DanmakuTask,
    ) -> Result<DanmakuReceipt, SendError> {
        #[derive(Deserialize)]
        struct DanmakuPostResponse {
            code: i32,
            #[serde(default)]
            message: String,
            #[serde(default)]
            data: Option<DanmakuPostData>,
        }

        #[derive(Deserialize)]
        struct DanmakuPostData {
            #[serde(default)]
            dmid: u64,
            #[serde(default)]
            dmid_str: String,
        }

        let wbi_keys = self.ensure_wbi_keys().await.map_err(|e| SendError::Retry {
            code: 0,
            message: format!("获取 WBI 密钥失败: {e}"),
        })?;

        let url = format!("{}/x/v2/dm/post", self.api_base_url);
        let rnd = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .to_string()
            + "000000";

        let mut params_for_sign: Vec<(&str, String)> = vec![
            ("type", "1".to_string()),
            ("oid", target.cid.to_string()),
            ("msg", dm.msg.clone()),
            ("progress", dm.progress.to_string()),
            ("color", dm.color.to_string()),
            ("fontsize", dm.fontsize.to_string()),
            ("pool", target.pool.to_string()),
            ("mode", dm.mode.to_string()),
            ("rnd", rnd),
            ("csrf", creds.csrf.clone()),
        ];
        if !target.bvid.is_empty() {
            params_for_sign.push(("bvid", target.bvid.clone()));
        }

        let (w_rid, wts) = sign_params(&params_for_sign, &wbi_keys.mixin_key);

        let mut form = params_for_sign;
        form.push(("w_rid", w_rid));
        form.push(("wts", wts));

        let cookie = self.build_cookie(Some(&creds.sessdata)).await;
        let resp = self
            .http
            .post(&url)
            .header(reqwest::header::COOKIE, cookie)
            .header(reqwest::header::REFERER, "https://www.bilibili.com/")
            .form(&form)
            .send()
            .await
            .map_err(|e| SendError::Retry {
                code: 0,
                message: format!("网络错误: {e}"),
            })?;

        let body: DanmakuPostResponse =
            parse_json_response(resp)
                .await
                .map_err(|e| SendError::Retry {
                    code: 0,
                    message: format!("网络错误: {e}"),
                })?;

        match body.code {
            0 => {
                let receipt = match body.data {
                    Some(d) => DanmakuReceipt {
                        dmid: (d.dmid != 0).then_some(d.dmid),
                        dmid_str: (!d.dmid_str.is_empty()).then_some(d.dmid_str),
                    },
                    None => DanmakuReceipt::default(),
                };
                Ok(receipt)
            }
            code => Err(classify_response(code, &body.message)),
        }
    }

    /// 带大小上限保护的 HTTP 文本拉取（流式读取，防止超大响应导致 OOM）
    pub async fn fetch_url_text_limited(&self, url: &str, max_bytes: usize) -> AppResult<String> {
        let mut resp = self.http.get(url).send().await?.error_for_status()?;
        if let Some(len) = resp.content_length()
            && len as usize > max_bytes
        {
            return Err(AppError::InvalidInput(format!(
                "远程响应体积 ({len} 字节) 超出允许上限 ({max_bytes} 字节)"
            )));
        }

        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(AppError::InvalidInput(format!(
                    "远程响应体积超出允许上限 ({max_bytes} 字节)"
                )));
            }
            buf.extend_from_slice(&chunk);
        }

        String::from_utf8(buf).map_err(|e| AppError::Http(format!("响应不是有效 UTF-8 文本: {e}")))
    }
}

impl DanmakuGateway for BiliClient {
    fn send_danmaku<'a>(
        &'a self,
        creds: &'a Credentials,
        target: &'a DanmakuTarget,
        dm: &'a DanmakuTask,
    ) -> BoxFuture<'a, Result<DanmakuReceipt, SendError>> {
        Box::pin(async move { self.post_danmaku(creds, target, dm).await })
    }
}

/// 检查 HTTP 状态码并反序列化 JSON 响应
pub(crate) async fn parse_json_response<T: DeserializeOwned>(
    resp: reqwest::Response,
) -> AppResult<T> {
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        let preview: String = text.chars().take(200).collect();
        return Err(AppError::Http(format!(
            "HTTP 状态异常 {}: {}",
            status.as_u16(),
            preview.trim()
        )));
    }
    serde_json::from_str::<T>(&text).map_err(|e| {
        let preview: String = text.chars().take(200).collect();
        AppError::Http(format!(
            "响应 JSON 解析失败: {e}（响应片段: {}）",
            preview.trim()
        ))
    })
}

/// 获取临时 buvid3（用于在触发 412 风控时携带浏览器设备指纹 Cookie 重试）
async fn fetch_buvid3(client: &reqwest::Client, api_base_url: &str) -> AppResult<String> {
    #[derive(Deserialize)]
    struct SpiResponse {
        code: i32,
        data: Option<SpiData>,
    }

    #[derive(Deserialize)]
    struct SpiData {
        b_3: String,
    }

    let url = format!("{}/x/frontend/finger/spi", api_base_url);
    let resp = client
        .get(&url)
        .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
        .send()
        .await?;
    let body: SpiResponse = parse_json_response(resp).await?;
    if body.code != 0 {
        return Err(AppError::Upstream {
            code: body.code,
            message: "获取 buvid3 失败".to_string(),
        });
    }
    body.data
        .map(|d| d.b_3)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Http("获取 buvid3 返回空数据".to_string()))
}
