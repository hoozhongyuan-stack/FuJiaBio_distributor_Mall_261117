//! 期初导入用例：客户 / 商品 / 期初库存 / 期初应收应付（C29、§13.1、U39）。
//!
//! 事务拆分是刻意的：
//! 1. 台账先独立提交（批次 + 每行原始数据），失败行才有东西可下载；
//! 2. 业务数据在**一个事务**内整批过账，任一行失败整批回滚，不出现半截库存或半截档案；
//! 3. 回滚后再独立提交逐行结果与批次状态。
//!
//! 期初库存只生成 `kind='opening'` 流水，不迁移历史订单（U39：历史订单数为 0）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, ShopTimeZone, TransactionHandle};
use b2b_modules::{
    CatalogFacade, CustomerFacade, IdentityFacade, ImportBatchView, ImportFacade, ImportKind,
    InventoryFacade, OpeningStockLine, PlatformFacade, ProductInput, ProductStatus, SkuInput,
    SkuUnitInput,
};
use serde_json::{Value, json};

use crate::actor::AuditActor;

/// 一行导入的失败信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRowFailure {
    pub row_no: i32,
    pub reason: String,
    pub payload: Value,
}

/// 导入行错误文案：`AppError::Validation` 把字段级原因展开，避免只落「参数校验失败」。
fn import_error_text(err: AppError) -> String {
    match err {
        AppError::Validation(fields) if !fields.is_empty() => fields
            .iter()
            .map(|field| format!("{}：{}", field.field, field.reason))
            .collect::<Vec<_>>()
            .join("；"),
        other => other.to_string(),
    }
}

/// 导入结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOutcome {
    pub batch_no: String,
    pub kind: ImportKind,
    pub total_rows: i32,
    pub success_rows: i32,
    pub failed: Vec<ImportRowFailure>,
}

impl ImportOutcome {
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.failed.is_empty()
    }
}

/// 期初导入用例。
#[derive(Clone)]
pub struct ImportWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    imports: Arc<ImportFacade>,
    platform: Arc<PlatformFacade>,
    catalog: Arc<CatalogFacade>,
    customer: Arc<CustomerFacade>,
    identity: Arc<IdentityFacade>,
    inventory: Arc<InventoryFacade>,
}

impl ImportWorkflow {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        imports: Arc<ImportFacade>,
        platform: Arc<PlatformFacade>,
        catalog: Arc<CatalogFacade>,
        customer: Arc<CustomerFacade>,
        identity: Arc<IdentityFacade>,
        inventory: Arc<InventoryFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            imports,
            platform,
            catalog,
            customer,
            identity,
            inventory,
        }
    }

    /// 执行一次导入：整批成功或整批业务回滚。
    pub async fn run(
        &self,
        kind: ImportKind,
        rows: &[Value],
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<ImportOutcome, AppError> {
        if rows.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "rows",
                "导入文件没有数据行",
            )]));
        }

        // 1) 台账先提交：批次与每行原始数据。
        let mut ledger_tx = self.uow.begin().await?;
        let batch_no = self
            .platform
            .next_document_no(
                &mut *ledger_tx,
                "IM",
                self.shop_tz.business_date(self.clock.now()),
            )
            .await?
            .to_string();
        let (batch_id, row_ids) = self
            .imports
            .create_batch(&mut *ledger_tx, &batch_no, kind, rows, actor.user_id)
            .await?;
        ledger_tx.commit().await?;

        // 2) 业务数据整批过账。
        let mut business_tx = self.uow.begin().await?;
        let mut failures: Vec<ImportRowFailure> = Vec::new();
        let mut ok_rows: Vec<i64> = Vec::new();

        for (index, (row_id, payload)) in row_ids.iter().zip(rows.iter()).enumerate() {
            let row_no = i32::try_from(index + 1).unwrap_or(i32::MAX);
            match self
                .apply_row(&mut *business_tx, kind, *row_id, payload, &batch_no)
                .await
            {
                Ok(()) => ok_rows.push(*row_id),
                Err(reason) => failures.push(ImportRowFailure {
                    row_no,
                    reason,
                    payload: payload.clone(),
                }),
            }
        }

        let succeeded = failures.is_empty();
        if succeeded {
            for row_id in &ok_rows {
                self.imports
                    .mark_row(&mut *business_tx, *row_id, true, None)
                    .await?;
            }
            self.imports
                .complete_batch(
                    &mut *business_tx,
                    batch_id,
                    true,
                    i32::try_from(ok_rows.len()).unwrap_or(i32::MAX),
                    0,
                )
                .await?;
            business_tx.commit().await?;
        } else {
            // 整批回滚：库存、档案、期初余额一起撤销。
            business_tx.rollback().await?;
        }

        // 3) 结果台账独立提交：失败行可下载。
        let mut result_tx = self.uow.begin().await?;
        if succeeded {
            // 已在上一步提交完成。
        } else {
            for row_id in &ok_rows {
                self.imports
                    .mark_row(&mut *result_tx, *row_id, true, None)
                    .await?;
            }
            for failure in &failures {
                let row_id = row_ids
                    .get(usize::try_from(failure.row_no - 1).unwrap_or(0))
                    .copied()
                    .unwrap_or_default();
                self.imports
                    .mark_row(&mut *result_tx, row_id, false, Some(&failure.reason))
                    .await?;
            }
            self.imports
                .complete_batch(
                    &mut *result_tx,
                    batch_id,
                    false,
                    0,
                    i32::try_from(failures.len()).unwrap_or(i32::MAX),
                )
                .await?;
        }
        result_tx.commit().await?;

        // 审计：只记批次维度，不含行内明细。
        let mut audit_tx = self.uow.begin().await?;
        let mut entry =
            b2b_modules::AuditEntry::ok("import.execute", "import_batches", Some(batch_id));
        entry.actor_user_id = actor.user_id;
        entry.actor_identity = actor.identity.clone();
        entry.after_data = Some(json!({
            "batch_no": batch_no,
            "kind": kind.as_str(),
            "total_rows": rows.len(),
            "success_rows": if succeeded { ok_rows.len() } else { 0 },
            "failed_rows": failures.len(),
        }));
        entry.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(&mut *audit_tx, &entry).await?;
        audit_tx.commit().await?;

        Ok(ImportOutcome {
            batch_no,
            kind,
            total_rows: i32::try_from(rows.len()).unwrap_or(i32::MAX),
            success_rows: if succeeded {
                i32::try_from(ok_rows.len()).unwrap_or(i32::MAX)
            } else {
                0
            },
            failed: failures,
        })
    }

    /// 批次与失败行（供下载用）。
    pub async fn batch(
        &self,
        batch_no: &str,
    ) -> Result<(ImportBatchView, Vec<b2b_modules::ImportRowView>), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let batch = self
                .imports
                .find_batch(&mut *tx, batch_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let rows = self.imports.rows(&mut *tx, batch.batch_id, true).await?;
            Ok((batch, rows))
        }
        .await;
        finish(tx, result).await
    }

    async fn apply_row(
        &self,
        tx: &mut dyn TransactionHandle,
        kind: ImportKind,
        row_id: i64,
        payload: &Value,
        batch_no: &str,
    ) -> Result<(), String> {
        match kind {
            ImportKind::OpeningStock => {
                self.apply_opening_stock(tx, row_id, payload, batch_no)
                    .await
            }
            ImportKind::Receivable => self.apply_receivable(tx, payload).await,
            ImportKind::Customer => self.apply_customer(tx, payload).await,
            ImportKind::Product => self.apply_product(tx, payload).await,
        }
    }

    async fn apply_opening_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        row_id: i64,
        payload: &Value,
        batch_no: &str,
    ) -> Result<(), String> {
        let warehouse_code = optional_str(payload, "warehouse_code").unwrap_or("MAIN");
        let sku_code = required_str(payload, "sku_code")?;
        let unit_name = required_str(payload, "unit_name")?;
        let qty = required_int(payload, "qty")?;
        if qty <= 0 {
            return Err("数量必须大于零".to_owned());
        }
        let unit_cost_cent = required_yuan_cent(payload, "unit_cost_yuan")?;

        let warehouse = self
            .inventory
            .warehouse_by_code(tx, warehouse_code)
            .await
            .map_err(|err| err.to_string())?
            .ok_or_else(|| format!("仓库编码不存在：{warehouse_code}"))?;

        let unit = self
            .catalog
            .find_sku_unit(tx, sku_code, unit_name)
            .await
            .map_err(|err| err.to_string())?
            .ok_or_else(|| format!("规格编码/销售单位不存在：{sku_code} / {unit_name}"))?;

        let qty_base = qty
            .checked_mul(unit.factor_to_base)
            .ok_or_else(|| "换算后数量溢出".to_owned())?;
        let amount_cent = qty
            .checked_mul(unit_cost_cent)
            .ok_or_else(|| "期初金额溢出".to_owned())?;

        self.inventory
            .post_opening_stock(
                tx,
                &OpeningStockLine {
                    import_row_id: row_id,
                    warehouse_id: warehouse,
                    sku_id: unit.sku_id,
                    qty_base,
                    amount_cent,
                    batch_no: batch_no.to_owned(),
                },
            )
            .await
            .map_err(|err| err.to_string())
    }

    async fn apply_receivable(
        &self,
        tx: &mut dyn TransactionHandle,
        payload: &Value,
    ) -> Result<(), String> {
        let phone = required_str(payload, "phone")?;
        let receivable_cent = required_yuan_cent_allow_negative(payload, "receivable_yuan")?;
        let note = optional_str(payload, "note").unwrap_or("");
        let customer = self
            .customer
            .find_by_phone(tx, phone)
            .await
            .map_err(|err| err.to_string())?
            .ok_or_else(|| format!("客户手机号不存在：{phone}"))?;
        self.customer
            .upsert_opening_balance(
                tx,
                &b2b_modules::OpeningBalanceInput {
                    customer_id: customer.customer_id,
                    receivable_cent,
                    note: note.to_owned(),
                },
                None,
            )
            .await
            .map_err(|err| err.to_string())
    }

    async fn apply_customer(
        &self,
        tx: &mut dyn TransactionHandle,
        payload: &Value,
    ) -> Result<(), String> {
        let phone = required_str(payload, "phone")?;
        let company_name = required_str(payload, "company_name")?;
        let contact_name = optional_str(payload, "contact_name").unwrap_or(company_name);
        let group_name = optional_str(payload, "group_name").unwrap_or("");
        let level_id = match optional_str(payload, "level_name") {
            Some(name) if !name.trim().is_empty() => Some(
                self.customer
                    .find_level_by_name(tx, name.trim())
                    .await
                    .map_err(|err| err.to_string())?
                    .ok_or_else(|| format!("客户等级不存在：{name}"))?,
            ),
            _ => None,
        };

        let shop = self
            .customer
            .shop_payment_methods(tx)
            .await
            .map_err(|err| err.to_string())?;

        let (_, identity_id, _) = self
            .identity
            .ensure_customer_identity(tx, phone)
            .await
            .map_err(import_error_text)?;

        self.customer
            .upsert_imported_customer(
                tx,
                identity_id,
                company_name,
                contact_name,
                phone,
                group_name,
                level_id,
                shop,
            )
            .await
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    async fn apply_product(
        &self,
        tx: &mut dyn TransactionHandle,
        payload: &Value,
    ) -> Result<(), String> {
        let product_name = required_str(payload, "product_name")?;
        let sku_code = required_str(payload, "sku_code")?;
        let unit_name = required_str(payload, "unit_name")?;
        let factor = required_int(payload, "factor")?;
        let base_price_cent = required_yuan_cent(payload, "base_price_yuan")?;
        let category_name = required_str(payload, "category_name")?;
        let spec_text = optional_str(payload, "spec_text").unwrap_or("");
        let product_code = optional_str(payload, "product_code");

        if let Some(code) = product_code {
            if self
                .catalog
                .find_product_by_code(tx, code)
                .await
                .map_err(|err| err.to_string())?
                .is_some()
            {
                return Err(format!("商品编码已存在，冲突不覆盖：{code}"));
            }
        }

        let category_id = match self
            .catalog
            .find_category_by_name(tx, None, category_name)
            .await
            .map_err(|err| err.to_string())?
        {
            Some(id) => id,
            None => {
                self.catalog
                    .create_category(tx, category_name, None, None, 0)
                    .await
                    .map_err(|err| err.to_string())?
                    .category_id
            }
        };

        let weight_kg_milli = optional_decimal_milli(payload, "weight_kg")?;

        self.catalog
            .create_product(
                tx,
                &ProductInput {
                    code: product_code.map(str::to_owned),
                    name: product_name.to_owned(),
                    category_id,
                    status: ProductStatus::On,
                    detail_html: String::new(),
                    image_keys: Vec::new(),
                    skus: vec![SkuInput {
                        code: Some(sku_code.to_owned()),
                        spec_text: spec_text.to_owned(),
                        base_unit: optional_str(payload, "base_unit")
                            .unwrap_or("瓶")
                            .to_owned(),
                        weight_kg_milli,
                        units: vec![SkuUnitInput {
                            unit_name: unit_name.to_owned(),
                            factor_to_base: factor,
                            base_price_cent,
                            min_order_qty: 1,
                            sellable: true,
                        }],
                        level_prices: Vec::new(),
                    }],
                },
            )
            .await
            .map_err(|err| err.to_string())?;
        Ok(())
    }
}

/// 解析带两位小数的「元」为分；不接受第三位小数与科学计数法。
pub fn parse_yuan_cent(raw: &str) -> Result<i64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("金额不能为空".to_owned());
    }
    let (negative, body) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed),
    };
    let mut parts = body.split('.');
    let yuan = parts.next().unwrap_or_default();
    let cents = parts.next().unwrap_or("0");
    if parts.next().is_some() {
        return Err(format!("金额格式不正确：{raw}"));
    }
    if yuan.is_empty() || !yuan.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("金额格式不正确：{raw}"));
    }
    if cents.len() > 2 || !cents.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("金额最多两位小数：{raw}"));
    }
    let yuan: i64 = yuan
        .parse()
        .map_err(|_| format!("金额超出可表示范围：{raw}"))?;
    let cents_num: i64 = if cents.is_empty() {
        0
    } else if cents.len() == 1 {
        format!("{cents}0").parse().unwrap_or_default()
    } else {
        cents.parse().unwrap_or_default()
    };
    let total = yuan
        .checked_mul(100)
        .and_then(|value| value.checked_add(cents_num))
        .ok_or_else(|| format!("金额超出可表示范围：{raw}"))?;
    Ok(if negative { -total } else { total })
}

fn required_str<'a>(payload: &'a Value, key: &str) -> Result<&'a str, String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("缺少必填列：{key}"))
}

fn optional_str<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn required_int(payload: &Value, key: &str) -> Result<i64, String> {
    match payload.get(key) {
        Some(Value::Number(number)) => number.as_i64().ok_or_else(|| format!("{key} 必须是整数")),
        Some(Value::String(text)) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| format!("{key} 必须是整数")),
        _ => Err(format!("缺少必填列：{key}")),
    }
}

fn required_yuan_cent(payload: &Value, key: &str) -> Result<i64, String> {
    let cent = required_yuan_cent_allow_negative(payload, key)?;
    if cent < 0 {
        return Err(format!("{key} 不能为负"));
    }
    Ok(cent)
}

fn required_yuan_cent_allow_negative(payload: &Value, key: &str) -> Result<i64, String> {
    match payload.get(key) {
        Some(Value::Number(number)) => {
            let text = number.to_string();
            parse_yuan_cent(&text).map_err(|err| format!("{key}：{err}"))
        }
        Some(Value::String(text)) => parse_yuan_cent(text).map_err(|err| format!("{key}：{err}")),
        _ => Err(format!("缺少必填列：{key}")),
    }
}

fn optional_decimal_milli(payload: &Value, key: &str) -> Result<Option<i64>, String> {
    let Some(raw) = payload.get(key) else {
        return Ok(None);
    };
    let text = match raw {
        Value::Null => return Ok(None),
        Value::Number(number) => number.to_string(),
        Value::String(text) if text.trim().is_empty() => return Ok(None),
        Value::String(text) => text.trim().to_owned(),
        _ => return Err(format!("{key} 必须是数字")),
    };
    let cent = parse_yuan_cent(&text).map_err(|err| format!("{key}：{err}"))?;
    Ok(Some(cent * 10))
}

async fn finish<T>(
    tx: Box<dyn TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::warn!(error = %rollback_err, "导入查询回滚失败");
            }
            Err(err)
        }
    }
}
