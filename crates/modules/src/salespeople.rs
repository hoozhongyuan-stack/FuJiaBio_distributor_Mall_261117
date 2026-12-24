//! 业务员档案模块（B3/S3）：`salespeople` 表的唯一写入主权。
//!
//! - 复用员工/身份体系（`identities.kind = 'salesperson'`），不建独立账号体系；
//! - `users` / `identities` 的写入归 `identity` 模块（`IdentityFacade::ensure_salesperson_identity`
//!   与 `set_identity_status`），本模块只写 `salespeople`（R2）；
//! - 档案启停不写客户归属变更、不清历史客户归属；停用同步身份状态由用例层编排；
//! - 同一 `identity_id` 唯一冲突由适配器翻译为 409（`STATE_CONFLICT`），不泄露约束名；
//! - 本层不取号、不开事务、不拼单号。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, IdentityId, TransactionHandle};
use chrono::{DateTime, Utc};

/// 业务员档案视图（契约 `Salesperson`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalespersonAdminView {
    pub salesperson_id: i64,
    pub identity_id: IdentityId,
    pub name: String,
    pub phone: String,
    pub region_text: String,
    pub remark: String,
    /// `salespeople.status`：`active` / `disabled`。
    pub status: String,
    /// 绑定身份状态 `identities.status`：`active` / `disabled`。
    pub identity_status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 业务员绑定身份（建档前校验：必须存在、是 `salesperson`、身份启用且未被档案占用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalespersonIdentityBinding {
    pub identity_id: IdentityId,
    /// `identities.kind`。
    pub kind: String,
    /// `identities.status`：`active` / `disabled`。
    pub status: String,
    /// 已绑定的业务员档案 id；未绑定为 `None`。
    pub salesperson_id: Option<i64>,
}

/// 业务员档案列表筛选（范围字段由会话注入，前端不可放宽）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalespersonFilter {
    pub status: Option<String>,
    /// 业务员范围收窄：`Some(identity_id)` 只返回该业务员身份自己的档案；
    /// `None` = `salesperson_scope=all` 不限。
    pub scope_identity_id: Option<IdentityId>,
    pub page: i64,
    pub page_size: i64,
}

/// 业务员档案仓库端口（`salespeople` 写入主权）。
pub trait SalespersonRepository: Send + Sync + std::fmt::Debug {
    /// 分页列表 + 总数；按 `scope_identity_id` 收窄（`Some` 仅本人，`None` 全店）。
    fn list_salespeople<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SalespersonFilter,
    ) -> BoxFuture<'a, Result<(Vec<SalespersonAdminView>, i64), AppError>>;

    fn find_salesperson<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
    ) -> BoxFuture<'a, Result<Option<SalespersonAdminView>, AppError>>;

    /// 行锁读（更新/启停串行化）；不存在返回 `None`。
    fn lock_salesperson<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
    ) -> BoxFuture<'a, Result<Option<SalespersonAdminView>, AppError>>;

    /// 按绑定身份查档案（重复建档预检）。
    fn find_by_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<SalespersonAdminView>, AppError>>;

    /// 身份绑定事实（存在性 / kind / 身份状态 / 已绑定档案 id）。
    fn find_identity_binding<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<SalespersonIdentityBinding>, AppError>>;

    /// 新建档案；同一 `identity_id` 重复（23505）返回 409 `STATE_CONFLICT`。
    #[allow(clippy::too_many_arguments)]
    fn create_salesperson<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        name: &'a str,
        phone: &'a str,
        region_text: &'a str,
        remark: &'a str,
    ) -> BoxFuture<'a, Result<SalespersonAdminView, AppError>>;

    /// 更新档案资料（姓名/手机号/区域/备注），返回受影响行数（0 = 不存在）。
    #[allow(clippy::too_many_arguments)]
    fn update_profile<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
        name: &'a str,
        phone: &'a str,
        region_text: &'a str,
        remark: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 条件改状态（`WHERE id = $1 AND status = $2`）；返回是否命中。
    fn set_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
        from_status: &'a str,
        to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;
}

/// 业务员档案门面。
#[derive(Debug, Clone)]
pub struct SalespeopleFacade {
    repo: Arc<dyn SalespersonRepository>,
}

impl SalespeopleFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn SalespersonRepository>) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SalespersonFilter,
    ) -> Result<(Vec<SalespersonAdminView>, i64), AppError> {
        self.repo.list_salespeople(tx, filter).await
    }

    pub async fn find(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
    ) -> Result<Option<SalespersonAdminView>, AppError> {
        self.repo.find_salesperson(tx, salesperson_id).await
    }

    pub async fn lock(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
    ) -> Result<Option<SalespersonAdminView>, AppError> {
        self.repo.lock_salesperson(tx, salesperson_id).await
    }

    pub async fn find_by_identity(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<SalespersonAdminView>, AppError> {
        self.repo.find_by_identity(tx, identity_id).await
    }

    pub async fn find_identity_binding(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<SalespersonIdentityBinding>, AppError> {
        self.repo.find_identity_binding(tx, identity_id).await
    }

    pub async fn create(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
        name: &str,
        phone: &str,
        region_text: &str,
        remark: &str,
    ) -> Result<SalespersonAdminView, AppError> {
        self.repo
            .create_salesperson(tx, identity_id, name, phone, region_text, remark)
            .await
    }

    pub async fn update_profile(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
        name: &str,
        phone: &str,
        region_text: &str,
        remark: &str,
    ) -> Result<u64, AppError> {
        self.repo
            .update_profile(tx, salesperson_id, name, phone, region_text, remark)
            .await
    }

    pub async fn set_status(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
        from_status: &str,
        to_status: &str,
    ) -> Result<bool, AppError> {
        self.repo
            .set_status(tx, salesperson_id, from_status, to_status)
            .await
    }
}
