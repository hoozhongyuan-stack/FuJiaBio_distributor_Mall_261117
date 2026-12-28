//! pricing 模块：取价顺序、等级价、一客一价、批量改价（唯一写入主权）。
//!
//! 取价顺序只在 `b2b_core::pricing` 实现一次，自主与代客共用（PRD §14 维护性验收）：
//! 客户专属价 → 指定金额的等级价 → 按默认折扣计算的等级价 → 基础价。
//!
//! 批量改价口径（C11）：
//! - 折扣基数固定为「该客户当前生效的等级价」，不把活动价或专属价当原值；
//! - 只作用于「未单独设置专属价」的规格与销售单位，已有专属价默认跳过，需显式勾选才覆盖；
//! - 覆盖式写入（以本次结果替换原值），重复批量不叠加；
//! - 预览逐项给出「原值 → 新值 → 来源」。

use std::sync::Arc;

use b2b_core::pricing::{BulkPriceMode, PriceSource, ResolvedPrice, bulk_price, resolve_price};
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, BoxFuture, CustomerId, FieldError, Money, QuoteId, SkuId, SkuUnitId,
    TransactionHandle, UserId, WarehouseId,
};
use chrono::{DateTime, Utc};
use serde_json::Value;

/// 取价行入参。
#[derive(Debug, Clone)]
pub struct PriceQueryLine {
    pub sku_unit_id: SkuUnitId,
    pub qty: i64,
}

/// 单行取价结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricedLine {
    pub sku_unit_id: SkuUnitId,
    pub sku_id: SkuId,
    /// 商品分类（券范围判定用；为空表示未分类）。
    pub category_id: Option<i64>,
    pub sku_code: String,
    /// 商品名与规格：下单时原样写入订单行快照（§5.1「已生成订单保留原名称」）。
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub qty: i64,
    pub unit_price: Money,
    pub source: PriceSource,
    pub coupon_allowed: bool,
    pub min_order_qty: i64,
    pub line_amount: Money,
    /// 提成规则快照（C14，按实际下单单位）。
    pub commission_kind: String,
    pub commission_amount_cent: Option<i64>,
    pub commission_ratio_bps: Option<i32>,
    /// 单位配送费（分）：行合计 = 单位费 × 数量，不进客户应付（C32）。
    pub delivery_fee_unit_cent: i64,
}

/// 报价结果：逐行价格 + 商品合计（不含配送费与提成，C32）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceQuote {
    pub customer_id: CustomerId,
    pub lines: Vec<PricedLine>,
    pub goods_amount: Money,
}

/// 一条销售单位的取价事实（repository 提供，规则在 core）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitPriceFacts {
    pub sku_unit_id: SkuUnitId,
    pub sku_id: SkuId,
    pub category_id: Option<i64>,
    pub sku_code: String,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    /// 提成规则（`commission_rules`，按销售单位；未配置视为 `none`）。
    pub commission_kind: String,
    pub commission_amount_cent: Option<i64>,
    pub commission_ratio_bps: Option<i32>,
    /// 单位配送费（`delivery_fee_rules`，按销售单位；未配置为 0）。
    pub delivery_fee_unit_cent: i64,
    pub factor_to_base: i64,
    pub base_price_cent: i64,
    pub min_order_qty: i64,
    /// 指定金额的等级价；`None` 表示按等级折扣自动计算。
    pub level_fixed_cent: Option<i64>,
    pub level_coupon_allowed: bool,
    /// 客户等级默认折扣（bps）；客户无等级时为 1000（原价）。
    pub level_discount_bps: i32,
    pub customer_amount_cent: Option<i64>,
    pub customer_coupon_allowed: bool,
}

impl UnitPriceFacts {
    /// 按取价顺序解析当前生效价格。
    pub fn resolve(&self) -> Result<ResolvedPrice, AppError> {
        resolve_price(
            Money::from_cent(self.base_price_cent),
            self.level_fixed_cent.map(Money::from_cent),
            self.level_coupon_allowed,
            self.level_discount_bps,
            self.customer_amount_cent
                .map(|cent| (Money::from_cent(cent), self.customer_coupon_allowed)),
        )
        .map_err(AppError::Validation)
    }

    /// 当前生效的等级价（批量改价的基数）。
    pub fn level_price(&self) -> Result<Money, AppError> {
        resolve_price(
            Money::from_cent(self.base_price_cent),
            self.level_fixed_cent.map(Money::from_cent),
            self.level_coupon_allowed,
            self.level_discount_bps,
            None,
        )
        .map(|resolved| resolved.amount)
        .map_err(AppError::Validation)
    }

    #[must_use]
    pub fn has_customer_price(&self) -> bool {
        self.customer_amount_cent.is_some()
    }
}

/// 一条生效价格（客户详情「一客一价」列表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectivePrice {
    pub sku_unit_id: SkuUnitId,
    pub sku_code: String,
    pub unit_name: String,
    pub amount: Money,
    pub source: PriceSource,
    pub coupon_allowed: bool,
    pub has_customer_price: bool,
}

/// 批量改价预览行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkChangeRow {
    pub sku_unit_id: SkuUnitId,
    pub sku_code: String,
    pub unit_name: String,
    pub current_amount: Money,
    pub current_source: PriceSource,
    /// 已存在专属价，默认跳过（需显式覆盖）。
    pub has_customer_price: bool,
    pub new_amount: Option<Money>,
    pub new_source: Option<PriceSource>,
    pub skipped: bool,
    pub skip_reason: Option<String>,
    /// 该行当前生效价格的用券开关（写专属价时沿用，不因批量改价被悄悄改变）。
    pub coupon_allowed: bool,
}

/// 批量改价预览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkChangePreview {
    pub customer_id: CustomerId,
    pub mode: String,
    pub include_existing: bool,
    pub rows: Vec<BulkChangeRow>,
    pub changed_count: usize,
    pub skipped_count: usize,
}

/// 批量改价执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkChangeResult {
    pub preview: BulkChangePreview,
    /// 实际写入的行（`sku_unit_id` + 原值 + 新值），用于审计与响应。
    pub written: Vec<BulkChangeRow>,
}

impl BulkChangeResult {
    /// 审计用前后快照（操作人、前后金额与时间由审计表补齐）。
    #[must_use]
    pub fn audit_before(&self) -> Value {
        Value::Array(
            self.written
                .iter()
                .map(|row| {
                    serde_json::json!({
                        "sku_unit_id": row.sku_unit_id.get(),
                        "amount_cent": row.current_amount.cent(),
                        "source": row.current_source.as_str(),
                    })
                })
                .collect(),
        )
    }

    #[must_use]
    pub fn audit_after(&self) -> Value {
        Value::Array(
            self.written
                .iter()
                .map(|row| {
                    serde_json::json!({
                        "sku_unit_id": row.sku_unit_id.get(),
                        "amount_cent": row.new_amount.map(Money::cent),
                        "source": row.new_source.map(PriceSource::as_str),
                    })
                })
                .collect(),
        )
    }
}

/// 专属价行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerPrice {
    pub sku_unit_id: SkuUnitId,
    pub amount: Money,
    pub coupon_allowed: bool,
}

/// pricing 数据入口。
pub trait PricingRepository: Send + Sync + std::fmt::Debug {
    /// 取指定销售单位的取价事实（客户无等级时 `level_discount_bps = 1000`）。
    fn price_facts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        sku_unit_ids: &'a [SkuUnitId],
    ) -> BoxFuture<'a, Result<Vec<UnitPriceFacts>, AppError>>;

    /// 该客户可见的全部可售单位（批量改价预览的候选集）。
    fn all_price_facts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<UnitPriceFacts>, AppError>>;

    /// 写入/覆盖专属价（`customer_prices` 的唯一写入口）。
    fn upsert_customer_price<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        sku_unit_id: SkuUnitId,
        amount_cent: i64,
        coupon_allowed: bool,
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 清空专属价（回落到等级价）。
    fn delete_customer_price<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        sku_unit_id: SkuUnitId,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    fn customer_prices<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<CustomerPrice>, AppError>>;
}

/// pricing 门面。
#[derive(Debug, Clone)]
pub struct PricingFacade {
    repo: Arc<dyn PricingRepository>,
}

impl PricingFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn PricingRepository>) -> Self {
        Self { repo }
    }

    /// 报价：逐行取价 + 合计；`qty` 必须大于零。
    pub async fn quote(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        lines: &[PriceQueryLine],
    ) -> Result<PriceQuote, AppError> {
        if lines.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "items",
                "至少选择一件商品",
            )]));
        }
        for line in lines {
            if line.qty <= 0 {
                return Err(AppError::Validation(vec![FieldError::new(
                    "qty",
                    "数量必须大于零",
                )]));
            }
        }

        let ids: Vec<SkuUnitId> = lines.iter().map(|line| line.sku_unit_id).collect();
        let facts = self.repo.price_facts(tx, customer_id, &ids).await?;

        let mut priced = Vec::with_capacity(lines.len());
        let mut total = Money::ZERO;
        for line in lines {
            let fact = facts
                .iter()
                .find(|fact| fact.sku_unit_id == line.sku_unit_id)
                .ok_or(AppError::NotFound)?;
            let resolved = fact.resolve()?;
            let line_amount = Money::from_cent(
                resolved
                    .amount
                    .cent()
                    .checked_mul(line.qty)
                    .ok_or_else(|| AppError::Internal("行金额溢出".to_owned()))?,
            );
            total = total
                .checked_add(line_amount)
                .ok_or_else(|| AppError::Internal("合计金额溢出".to_owned()))?;
            priced.push(PricedLine {
                sku_unit_id: fact.sku_unit_id,
                sku_id: fact.sku_id,
                category_id: fact.category_id,
                sku_code: fact.sku_code.clone(),
                product_name: fact.product_name.clone(),
                spec_text: fact.spec_text.clone(),
                unit_name: fact.unit_name.clone(),
                factor_to_base: fact.factor_to_base,
                qty: line.qty,
                unit_price: resolved.amount,
                source: resolved.source,
                coupon_allowed: resolved.coupon_allowed,
                min_order_qty: fact.min_order_qty,
                line_amount,
                commission_kind: fact.commission_kind.clone(),
                commission_amount_cent: fact.commission_amount_cent,
                commission_ratio_bps: fact.commission_ratio_bps,
                delivery_fee_unit_cent: fact.delivery_fee_unit_cent,
            });
        }

        Ok(PriceQuote {
            customer_id,
            lines: priced,
            goods_amount: total,
        })
    }

    /// 客户当前全部生效价格（详情页「生效值及来源」）。
    pub async fn effective_prices(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> Result<Vec<EffectivePrice>, AppError> {
        let facts = self.repo.all_price_facts(tx, customer_id).await?;
        let mut out = Vec::with_capacity(facts.len());
        for fact in facts {
            let resolved = fact.resolve()?;
            out.push(EffectivePrice {
                sku_unit_id: fact.sku_unit_id,
                sku_code: fact.sku_code.clone(),
                unit_name: fact.unit_name.clone(),
                amount: resolved.amount,
                source: resolved.source,
                coupon_allowed: resolved.coupon_allowed,
                has_customer_price: fact.has_customer_price(),
            });
        }
        Ok(out)
    }

    /// 批量改价预览（不写库）。
    pub async fn bulk_preview(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        mode: BulkPriceMode,
        include_existing: bool,
    ) -> Result<BulkChangePreview, AppError> {
        let facts = self.repo.all_price_facts(tx, customer_id).await?;
        build_preview(customer_id, mode, include_existing, facts)
    }

    /// 批量改价执行：只写预览中未跳过的行，覆盖式，不叠加。
    pub async fn apply_bulk(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        mode: BulkPriceMode,
        include_existing: bool,
        actor_user_id: Option<UserId>,
    ) -> Result<BulkChangeResult, AppError> {
        let facts = self.repo.all_price_facts(tx, customer_id).await?;
        let preview = build_preview(customer_id, mode, include_existing, facts)?;

        let mut written = Vec::new();
        for row in &preview.rows {
            let Some(new_amount) = row.new_amount else {
                continue;
            };
            self.repo
                .upsert_customer_price(
                    tx,
                    customer_id,
                    row.sku_unit_id,
                    new_amount.cent(),
                    // 专属价用券开关沿用该单位当前生效价格的开关，不因批量改价被悄悄打开。
                    row.coupon_allowed,
                    actor_user_id,
                )
                .await?;
            written.push(row.clone());
        }

        Ok(BulkChangeResult { preview, written })
    }

    /// 单条设置专属价（客户详情按规格/单位维护）。
    pub async fn set_customer_price(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        sku_unit_id: SkuUnitId,
        amount_cent: i64,
        coupon_allowed: bool,
        actor_user_id: Option<UserId>,
    ) -> Result<(), AppError> {
        if amount_cent <= 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "amount_cent",
                "专属价金额必须大于零；清空请用 DELETE",
            )]));
        }
        self.repo
            .upsert_customer_price(
                tx,
                customer_id,
                sku_unit_id,
                amount_cent,
                coupon_allowed,
                actor_user_id,
            )
            .await
    }

    pub async fn clear_customer_price(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        sku_unit_id: SkuUnitId,
    ) -> Result<bool, AppError> {
        self.repo
            .delete_customer_price(tx, customer_id, sku_unit_id)
            .await
    }

    pub async fn customer_prices(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> Result<Vec<CustomerPrice>, AppError> {
        self.repo.customer_prices(tx, customer_id).await
    }
}

impl BulkChangeRow {
    /// 该行是否会真正写入（预览已判定跳过的行不写）。
    #[must_use]
    pub fn will_write(&self) -> bool {
        !self.skipped && self.new_amount.is_some()
    }
}

fn build_preview(
    customer_id: CustomerId,
    mode: BulkPriceMode,
    include_existing: bool,
    facts: Vec<UnitPriceFacts>,
) -> Result<BulkChangePreview, AppError> {
    let mut rows = Vec::with_capacity(facts.len());
    let mut changed = 0usize;
    let mut skipped = 0usize;

    for fact in facts {
        let level_amount = fact.level_price()?;
        let current = fact.resolve()?;
        let has_customer = fact.has_customer_price();

        let (new_amount, new_source, skip_reason) = if has_customer && !include_existing {
            (
                None,
                None,
                Some("已有专属价，默认跳过（需显式勾选覆盖）".to_owned()),
            )
        } else {
            match bulk_price(level_amount, mode).map_err(AppError::Validation)? {
                Some(amount) => (Some(amount), Some(PriceSource::Customer), None),
                None => (None, None, Some("改价后金额非正，已跳过".to_owned())),
            }
        };

        if skip_reason.is_some() {
            skipped += 1;
        } else {
            changed += 1;
        }

        rows.push(BulkChangeRow {
            sku_unit_id: fact.sku_unit_id,
            sku_code: fact.sku_code.clone(),
            unit_name: fact.unit_name.clone(),
            current_amount: current.amount,
            current_source: current.source,
            has_customer_price: has_customer,
            new_amount,
            new_source,
            skipped: skip_reason.is_some(),
            skip_reason,
            coupon_allowed: current.coupon_allowed,
        });
    }

    Ok(BulkChangePreview {
        customer_id,
        mode: mode.as_str().to_owned(),
        include_existing,
        rows,
        changed_count: changed,
        skipped_count: skipped,
    })
}

// -----------------------------------------------------------------------------
// 报价单据化（M2-03）：快照 + 版本摘要 + 有效期（只算不占）
// -----------------------------------------------------------------------------

/// 报价渠道：客户自购 / 业务员代客。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteChannel {
    SelfPurchase,
    Assisted,
}

impl QuoteChannel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SelfPurchase => "self",
            Self::Assisted => "assisted",
        }
    }
}

/// 报价行草稿：取价结果 + 分摊，尚未落库。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteDraftLine {
    pub sku_unit_id: SkuUnitId,
    pub factor_to_base: i64,
    pub qty: i64,
    pub unit_price: Money,
    pub source: PriceSource,
    pub coupon_allowed: bool,
    pub line_amount: Money,
    pub discount_share: Money,
}

impl QuoteDraftLine {
    /// 基础单位数量（`qty × factor_to_base`）。
    pub fn base_qty(&self) -> Result<i64, AppError> {
        self.qty
            .checked_mul(self.factor_to_base)
            .ok_or_else(|| AppError::Internal("报价行基础数量溢出".to_owned()))
    }
}

/// 报价里的单张券（含抵扣额与顺序，M2-05A 多券）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteCoupon {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub name: String,
    pub face_cent: i64,
    pub discount_cent: i64,
    pub sort_no: i32,
}

/// 报价草稿：工作流算好的事实，由门面固化成快照并落库。
#[derive(Debug, Clone)]
pub struct QuoteDraft {
    pub customer_id: CustomerId,
    pub acting_user_id: Option<UserId>,
    pub channel: QuoteChannel,
    pub warehouse_id: WarehouseId,
    pub address_id: Option<i64>,
    pub expected_slot: Option<String>,
    pub goods_amount: Money,
    pub discount: Money,
    pub payable: Money,
    pub payment_methods: Vec<String>,
    pub min_order_cent: i64,
    pub expires_at: DateTime<Utc>,
    pub lines: Vec<QuoteDraftLine>,
    /// 多券抵扣明细（M2-05A）；无券为空数组，顺序即 `sort_no`。
    pub coupons: Vec<QuoteCoupon>,
}

impl QuoteDraft {
    /// 版本快照：价格/等级/支付权限/地址/券集合（M2-03 无券，`coupons` 恒为空数组）。
    ///
    /// **不含**时间与报价 id：同一批事实跨请求得到同一摘要（U42）；
    /// 价格、数量、支付权限、地址任一变化都会改变摘要（U51）。
    pub fn snapshot(&self) -> Result<Value, AppError> {
        let mut items = Vec::with_capacity(self.lines.len());
        for line in &self.lines {
            items.push(serde_json::json!({
                "sku_unit_id": line.sku_unit_id.get(),
                "qty": line.qty,
                "base_qty": line.base_qty()?,
                "unit_price_cent": line.unit_price.cent(),
                "price_source": line.source.as_str(),
                "coupon_allowed": line.coupon_allowed,
                "line_amount_cent": line.line_amount.cent(),
                "discount_share_cent": line.discount_share.cent(),
            }));
        }
        Ok(serde_json::json!({
            "customer_id": self.customer_id.get(),
            "channel": self.channel.as_str(),
            "warehouse_id": self.warehouse_id.get(),
            "address_id": self.address_id,
            "expected_slot": self.expected_slot,
            "goods_amount_cent": self.goods_amount.cent(),
            "discount_cent": self.discount.cent(),
            "payable_cent": self.payable.cent(),
            "min_order_cent": self.min_order_cent,
            "payment_methods": self.payment_methods,
            "coupons": self
                .coupons
                .iter()
                .map(|coupon| {
                    serde_json::json!({
                        "coupon_instance_id": coupon.coupon_instance_id,
                        "coupon_id": coupon.coupon_id,
                        "face_cent": coupon.face_cent,
                        "discount_cent": coupon.discount_cent,
                        "sort_no": coupon.sort_no,
                    })
                })
                .collect::<Vec<_>>(),
            "items": items,
        }))
    }
}

/// 报价行视图（生成与查询共用同一形状）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteLineView {
    pub sku_unit_id: SkuUnitId,
    pub qty: i64,
    pub base_qty: i64,
    pub unit_price_cent: i64,
    pub price_source: String,
    pub coupon_allowed: bool,
    pub line_amount_cent: i64,
    pub discount_share_cent: i64,
}

/// 报价视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteView {
    pub quote_id: i64,
    pub customer_id: CustomerId,
    /// 报价渠道（`self`/`assisted`）：提交订单时原样写入 `orders.channel`。
    pub channel: String,
    pub warehouse_id: WarehouseId,
    pub address_id: Option<i64>,
    pub expected_slot: Option<String>,
    pub goods_amount_cent: i64,
    pub discount_cent: i64,
    pub payable_cent: i64,
    pub status: String,
    pub expires_at: DateTime<Utc>,
    pub version_hash: String,
    /// 店铺启用 ∩ 客户获准的交集；从快照读回，查询时不必再取一次客户档案。
    pub payment_methods: Vec<String>,
    pub min_order_cent: i64,
    pub lines: Vec<QuoteLineView>,
    /// 多券抵扣明细（与 `quotes.price_snapshot.coupons` 一致）。
    pub coupons: Vec<QuoteCoupon>,
}

/// 报价数据入口（`quotes` / `quote_items` 的唯一写入主权）。
pub trait QuoteRepository: Send + Sync + std::fmt::Debug {
    /// 仓库必须是启用状态：报价绑定单仓，不跨仓。
    fn warehouse_active<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 写入报价与行，返回 `quote_id`。
    fn insert_quote<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        draft: &'a QuoteDraft,
        snapshot: Value,
        version_hash: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    /// 按 id 查询报价（含行与快照里的支付权限）。
    fn find_quote<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        quote_id: QuoteId,
    ) -> BoxFuture<'a, Result<Option<QuoteView>, AppError>>;

    /// 按 id 查询报价并加行锁（提交订单专用）。
    ///
    /// 两个请求同时用同一张报价下单时，后到者在此等待先到者提交，随后读到
    /// `consumed` 并返回 409——`orders.quote_id` 唯一约束只做最后兜底。
    fn lock_quote<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        quote_id: QuoteId,
    ) -> BoxFuture<'a, Result<Option<QuoteView>, AppError>>;

    /// 报价置 `consumed`：条件更新 `open → consumed`，返回是否命中（0 行即已被消费）。
    fn consume<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        quote_id: QuoteId,
    ) -> BoxFuture<'a, Result<bool, AppError>>;
}

/// 报价门面。
#[derive(Debug, Clone)]
pub struct QuoteFacade {
    repo: Arc<dyn QuoteRepository>,
}

impl QuoteFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn QuoteRepository>) -> Self {
        Self { repo }
    }

    /// 生成报价：只算不占（不写预留、不动券实例、不锁库存行）。
    pub async fn create(
        &self,
        tx: &mut dyn TransactionHandle,
        draft: &QuoteDraft,
    ) -> Result<QuoteView, AppError> {
        if draft.lines.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "items",
                "至少选择一件商品",
            )]));
        }
        if draft.payable.cent() < 0 || draft.discount.cent() > draft.goods_amount.cent() {
            return Err(AppError::Validation(vec![FieldError::new(
                "discount_cent",
                "优惠不能超过商品合计",
            )]));
        }
        let expected = draft
            .goods_amount
            .checked_sub(draft.discount)
            .ok_or_else(|| AppError::Internal("应付金额计算溢出".to_owned()))?;
        if expected != draft.payable {
            return Err(AppError::Internal(
                "应付金额必须等于商品合计减去优惠".to_owned(),
            ));
        }
        if !self.repo.warehouse_active(tx, draft.warehouse_id).await? {
            return Err(AppError::Validation(vec![FieldError::new(
                "warehouse_id",
                "仓库不存在或已停用",
            )]));
        }

        let snapshot = draft.snapshot()?;
        let version_hash = quote_version_hash(&snapshot);
        let quote_id = self
            .repo
            .insert_quote(tx, draft, snapshot, &version_hash)
            .await?;

        let mut lines = Vec::with_capacity(draft.lines.len());
        for line in &draft.lines {
            lines.push(QuoteLineView {
                sku_unit_id: line.sku_unit_id,
                qty: line.qty,
                base_qty: line.base_qty()?,
                unit_price_cent: line.unit_price.cent(),
                price_source: line.source.as_str().to_owned(),
                coupon_allowed: line.coupon_allowed,
                line_amount_cent: line.line_amount.cent(),
                discount_share_cent: line.discount_share.cent(),
            });
        }

        Ok(QuoteView {
            quote_id,
            customer_id: draft.customer_id,
            channel: draft.channel.as_str().to_owned(),
            warehouse_id: draft.warehouse_id,
            address_id: draft.address_id,
            expected_slot: draft.expected_slot.clone(),
            goods_amount_cent: draft.goods_amount.cent(),
            discount_cent: draft.discount.cent(),
            payable_cent: draft.payable.cent(),
            status: "open".to_owned(),
            expires_at: draft.expires_at,
            version_hash,
            payment_methods: draft.payment_methods.clone(),
            min_order_cent: draft.min_order_cent,
            lines,
            coupons: draft.coupons.clone(),
        })
    }

    pub async fn get(
        &self,
        tx: &mut dyn TransactionHandle,
        quote_id: QuoteId,
    ) -> Result<Option<QuoteView>, AppError> {
        self.repo.find_quote(tx, quote_id).await
    }

    /// 提交订单前锁定报价行（与 `consume` 同事务，提交时释放）。
    pub async fn lock(
        &self,
        tx: &mut dyn TransactionHandle,
        quote_id: QuoteId,
    ) -> Result<Option<QuoteView>, AppError> {
        self.repo.lock_quote(tx, quote_id).await
    }

    /// 报价置 `consumed`；返回 `false` 表示已被其它请求消费。
    pub async fn consume(
        &self,
        tx: &mut dyn TransactionHandle,
        quote_id: QuoteId,
    ) -> Result<bool, AppError> {
        self.repo.consume(tx, quote_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(
        id: i64,
        base: i64,
        fixed: Option<i64>,
        discount: i32,
        customer: Option<i64>,
    ) -> UnitPriceFacts {
        UnitPriceFacts {
            sku_unit_id: SkuUnitId::new(id),
            sku_id: SkuId::new(id),
            category_id: Some(1),
            sku_code: format!("S{id:06}"),
            product_name: "测试商品".to_owned(),
            spec_text: "500ml".to_owned(),
            unit_name: "箱".to_owned(),
            commission_kind: "none".to_owned(),
            commission_amount_cent: None,
            commission_ratio_bps: None,
            delivery_fee_unit_cent: 0,
            factor_to_base: 12,
            base_price_cent: base,
            min_order_qty: 1,
            level_fixed_cent: fixed,
            level_coupon_allowed: true,
            level_discount_bps: discount,
            customer_amount_cent: customer,
            customer_coupon_allowed: true,
        }
    }

    #[test]
    fn resolve_follows_precedence_for_u20() {
        // U20：基础 100、等级九折、指定 85、专属 82
        let fact = facts(1, 10_000, Some(8_500), 900, Some(8_200));
        assert_eq!(fact.resolve().unwrap().amount, Money::from_cent(8_200));
        assert_eq!(fact.resolve().unwrap().source, PriceSource::Customer);

        let no_customer = facts(1, 10_000, Some(8_500), 900, None);
        assert_eq!(
            no_customer.resolve().unwrap().amount,
            Money::from_cent(8_500)
        );
        assert_eq!(
            no_customer.resolve().unwrap().source,
            PriceSource::LevelFixed
        );

        let auto = facts(1, 10_000, None, 900, None);
        assert_eq!(auto.resolve().unwrap().amount, Money::from_cent(9_000));
        assert_eq!(auto.resolve().unwrap().source, PriceSource::LevelDiscount);
    }

    #[test]
    fn bulk_preview_skips_existing_customer_price_by_default() {
        let mut existing = facts(2, 5_000, None, 1000, Some(4_000));
        existing.unit_name = "瓶".to_owned();
        let preview = build_preview(
            CustomerId::new(9),
            BulkPriceMode::Discount { discount_bps: 900 },
            false,
            vec![facts(1, 5_000, None, 1000, None), existing],
        )
        .unwrap();

        assert_eq!(preview.changed_count, 1);
        assert_eq!(preview.skipped_count, 1);
        let skipped = preview.rows.iter().find(|row| row.skipped).unwrap();
        assert_eq!(skipped.sku_unit_id, SkuUnitId::new(2));
        assert!(skipped.has_customer_price);
        assert_eq!(skipped.current_amount, Money::from_cent(4_000));
        assert!(skipped.new_amount.is_none());

        let changed = preview.rows.iter().find(|row| !row.skipped).unwrap();
        assert_eq!(changed.current_amount, Money::from_cent(5_000));
        assert_eq!(changed.current_source, PriceSource::LevelDiscount);
        assert_eq!(changed.new_amount, Some(Money::from_cent(4_500)));
        assert_eq!(changed.new_source, Some(PriceSource::Customer));
    }

    #[test]
    fn bulk_preview_uses_level_price_not_customer_price_as_base() {
        // 已有专属价 40 元、等级价 50 元：显式覆盖时 9 折按 50×0.9=45，而不是 40×0.9=36。
        let preview = build_preview(
            CustomerId::new(9),
            BulkPriceMode::Discount { discount_bps: 900 },
            true,
            vec![facts(1, 5_000, None, 1000, Some(4_000))],
        )
        .unwrap();
        assert_eq!(preview.rows[0].current_amount, Money::from_cent(4_000));
        assert_eq!(preview.rows[0].new_amount, Some(Money::from_cent(4_500)));
    }

    #[test]
    fn bulk_decrease_below_zero_is_skipped() {
        let preview = build_preview(
            CustomerId::new(9),
            BulkPriceMode::Decrease { amount_cent: 600 },
            false,
            vec![facts(1, 500, None, 1000, None)],
        )
        .unwrap();
        assert!(preview.rows[0].skipped);
        assert!(preview.rows[0].new_amount.is_none());
        assert_eq!(preview.changed_count, 0);
    }

    fn draft(unit_price_cent: i64, qty: i64) -> QuoteDraft {
        QuoteDraft {
            customer_id: CustomerId::new(7),
            acting_user_id: None,
            channel: QuoteChannel::SelfPurchase,
            warehouse_id: WarehouseId::new(3),
            address_id: Some(11),
            expected_slot: Some("am".to_owned()),
            goods_amount: Money::from_cent(unit_price_cent * qty),
            discount: Money::ZERO,
            payable: Money::from_cent(unit_price_cent * qty),
            payment_methods: vec!["cod".to_owned()],
            min_order_cent: 10_000,
            expires_at: DateTime::from_timestamp(1_800_000_000, 0).expect("合法时间"),
            lines: vec![QuoteDraftLine {
                sku_unit_id: SkuUnitId::new(5),
                factor_to_base: 12,
                qty,
                unit_price: Money::from_cent(unit_price_cent),
                source: PriceSource::LevelFixed,
                coupon_allowed: true,
                line_amount: Money::from_cent(unit_price_cent * qty),
                discount_share: Money::ZERO,
            }],
            coupons: Vec::new(),
        }
    }

    #[test]
    fn quote_snapshot_is_stable_and_price_sensitive() {
        // U42：同一批事实两次生成摘要一致；有效期变化不影响摘要（时间不参与版本）。
        let first = draft(5200, 2);
        let mut second = draft(5200, 2);
        second.expires_at = DateTime::from_timestamp(1_900_000_000, 0).expect("合法时间");

        let a = first.snapshot().unwrap();
        let b = second.snapshot().unwrap();
        assert_eq!(quote_version_hash(&a), quote_version_hash(&b));

        // U51：改价后摘要必须变化，提交时才能判出 QUOTE_CHANGED。
        let changed = draft(5500, 2).snapshot().unwrap();
        assert_ne!(quote_version_hash(&a), quote_version_hash(&changed));
    }

    #[test]
    fn quote_draft_line_computes_base_qty() {
        let line = &draft(5200, 2).lines[0];
        assert_eq!(line.base_qty().unwrap(), 24);
    }
}
