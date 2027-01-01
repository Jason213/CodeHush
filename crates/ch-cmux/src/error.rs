/// 访问 cmux 本地接口时的错误。
#[derive(Debug, thiserror::Error)]
pub enum CmuxError {
    /// cmux 没有运行：接口文件不存在、拒绝连接，或连接被对端关闭。
    #[error("cmux 未运行")]
    NotRunning,
    /// cmux 开着，但没有允许别的程序连接它。
    #[error("cmux 没有允许轻码连接")]
    Refused,
    /// cmux 返回了业务错误。
    #[error("cmux 返回错误 {code}：{message}")]
    Rpc {
        /// cmux 给出的错误代码，如 `not_found`。
        code: String,
        /// cmux 给出的说明文字。
        message: String,
    },
    /// 应答不符合约定格式。
    #[error("cmux 应答格式不符：{0}")]
    Protocol(String),
    /// 在限定时间内没有得到应答。
    #[error("等待 cmux 应答超时")]
    Timeout,
    /// 其他输入输出错误。
    #[error("访问 cmux 接口失败：{0}")]
    Io(#[from] std::io::Error),
}
