//! 商品仓库（PostgreSQL）：分类、商品、规格、销售单位、等级价（资料侧）。
//!
//! 库存与成本不在这里读：客户侧「可用库存」由 inventory 模块汇总，本仓库只提供资料。
//! 商品/规格编码留空时按档案 id 生成（C22：自动生成、可改一次）。

use b2b_core::ports::BoxFuture;
use b2b_core::{
    AppError, CategoryId, CustomerLevelId, ProductId, SkuId, SkuUnitId, TransactionHandle,
};
use sqlx::{Postgres, QueryBuilder, Row};

use b2b_modules::{
    CatalogRepository, CategoryNode, LevelPriceInput, LevelPriceView, ProductFilter, ProductInput,
    ProductStatus, ProductUpdateInput, ProductView, SkuUnitRef, SkuUnitView, SkuView,
    WarehouseView,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 商品仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgCatalog;

impl CatalogRepository for PgCatalog {
    fn categories<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        include_hidden: bool,
    ) -> BoxFuture<'a, Result<Vec<CategoryNode>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT c.id, c.name, c.parent_id, c.icon_key, c.sort_no, c.hidden,
                       (SELECT count(*) FROM products p WHERE p.category_id = c.id) AS product_count
                  FROM categories c
                 WHERE (NOT $1::boolean OR NOT c.hidden)
                 ORDER BY c.sort_no, c.id
                "#,
            )
            .bind(!include_hidden)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter()
                .map(|row| {
                    Ok(CategoryNode {
                        category_id: CategoryId::new(row.try_get("id").map_err(map_sqlx_error)?),
                        name: row.try_get("name").map_err(map_sqlx_error)?,
                        parent_id: row
                            .try_get::<Option<i64>, _>("parent_id")
                            .map_err(map_sqlx_error)?
                            .map(CategoryId::new),
                        icon_key: row.try_get("icon_key").map_err(map_sqlx_error)?,
                        sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
                        hidden: row.try_get("hidden").map_err(map_sqlx_error)?,
                        product_count: row.try_get("product_count").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn products<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ProductFilter,
    ) -> BoxFuture<'a, Result<(Vec<ProductView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            let mut count: QueryBuilder<Postgres> =
                QueryBuilder::new("SELECT count(*) FROM products p WHERE 1 = 1");
            push_product_filters(&mut count, filter);
            let total: i64 = count
                .build_query_scalar()
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            let mut query: QueryBuilder<Postgres> =
                QueryBuilder::new("SELECT p.id FROM products p WHERE 1 = 1");
            push_product_filters(&mut query, filter);
            if let Some(ids) = filter.ids.as_deref() {
                // 批量 ids 查询按请求顺序返回（去重后 1..=100）；不存在的 id 由 WHERE 过滤。
                query
                    .push(" ORDER BY array_position(")
                    .push_bind(ids.to_vec())
                    .push("::bigint[], p.id), p.id LIMIT ")
                    .push_bind(if filter.page_size <= 0 {
                        20
                    } else {
                        filter.page_size
                    })
                    .push(" OFFSET ")
                    .push_bind(b2b_core::pagination::page_offset(
                        filter.page,
                        filter.page_size,
                    ));
            } else {
                query
                    .push(" ORDER BY p.updated_at DESC, p.id DESC LIMIT ")
                    .push_bind(if filter.page_size <= 0 {
                        20
                    } else {
                        filter.page_size
                    })
                    .push(" OFFSET ")
                    .push_bind(b2b_core::pagination::page_offset(
                        filter.page,
                        filter.page_size,
                    ));
            }

            let ids: Vec<i64> = query
                .build_query_scalar()
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            let mut products = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(product) = load_product(tx, ProductId::new(id)).await? {
                    products.push(product);
                }
            }
            Ok((products, total))
        })
    }

    fn product<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        product_id: ProductId,
    ) -> BoxFuture<'a, Result<Option<ProductView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            load_product(tx, product_id).await
        })
    }

    fn create_category<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
        parent_id: Option<CategoryId>,
        icon_key: Option<&'a str>,
        sort_no: i32,
    ) -> BoxFuture<'a, Result<CategoryNode, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 只允许二级：父分类自身不能有父级。
            if let Some(parent) = parent_id {
                let is_top: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM categories WHERE id = $1 AND parent_id IS NULL)",
                )
                .bind(parent.get())
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if !is_top {
                    return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                        "parent_id",
                        "二级分类必须挂在一级分类下",
                    )]));
                }
            }

            let row = sqlx::query(
                r#"
                INSERT INTO categories (name, parent_id, icon_key, sort_no)
                VALUES ($1, $2, $3, $4)
                RETURNING id, name, parent_id, icon_key, sort_no, hidden
                "#,
            )
            .bind(name)
            .bind(parent_id.map(CategoryId::get))
            .bind(icon_key)
            .bind(sort_no)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_category_conflict)?;

            Ok(CategoryNode {
                category_id: CategoryId::new(row.try_get("id").map_err(map_sqlx_error)?),
                name: row.try_get("name").map_err(map_sqlx_error)?,
                parent_id: row
                    .try_get::<Option<i64>, _>("parent_id")
                    .map_err(map_sqlx_error)?
                    .map(CategoryId::new),
                icon_key: row.try_get("icon_key").map_err(map_sqlx_error)?,
                sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
                hidden: row.try_get("hidden").map_err(map_sqlx_error)?,
                product_count: 0,
            })
        })
    }

    fn update_category<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        category_id: CategoryId,
        name: &'a str,
        parent_id: Option<CategoryId>,
        icon_key: Option<&'a str>,
        sort_no: i32,
        hidden: bool,
    ) -> BoxFuture<'a, Result<CategoryNode, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if parent_id == Some(category_id) {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "parent_id",
                    "分类不能作为自己的父级",
                )]));
            }
            if let Some(parent) = parent_id {
                let is_top: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM categories WHERE id = $1 AND parent_id IS NULL)",
                )
                .bind(parent.get())
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if !is_top {
                    return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                        "parent_id",
                        "二级分类必须挂在一级分类下",
                    )]));
                }
                let has_children: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM categories WHERE parent_id = $1)",
                )
                .bind(category_id.get())
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if has_children {
                    return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                        "parent_id",
                        "已有子分类的一级分类不能再挂到其他分类下",
                    )]));
                }
            }
            let row = sqlx::query(
                r#"
                UPDATE categories
                   SET name = $2, parent_id = $3, icon_key = $4, sort_no = $5, hidden = $6
                 WHERE id = $1
                RETURNING id, name, parent_id, icon_key, sort_no, hidden
                "#,
            )
            .bind(category_id.get())
            .bind(name)
            .bind(parent_id.map(CategoryId::get))
            .bind(icon_key)
            .bind(sort_no)
            .bind(hidden)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_category_conflict)?
            .ok_or(AppError::NotFound)?;
            let product_count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM products WHERE category_id = $1")
                    .bind(category_id.get())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(CategoryNode {
                category_id: CategoryId::new(row.try_get("id").map_err(map_sqlx_error)?),
                name: row.try_get("name").map_err(map_sqlx_error)?,
                parent_id: row
                    .try_get::<Option<i64>, _>("parent_id")
                    .map_err(map_sqlx_error)?
                    .map(CategoryId::new),
                icon_key: row.try_get("icon_key").map_err(map_sqlx_error)?,
                sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
                hidden: row.try_get("hidden").map_err(map_sqlx_error)?,
                product_count,
            })
        })
    }

    fn delete_category<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        category_id: CategoryId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM categories WHERE id = $1)")
                    .bind(category_id.get())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if !exists {
                return Err(AppError::NotFound);
            }
            let in_use: bool = sqlx::query_scalar(
                r#"
                SELECT EXISTS (
                  SELECT 1 FROM categories WHERE parent_id = $1
                  UNION ALL
                  SELECT 1 FROM products WHERE category_id = $1
                )
                "#,
            )
            .bind(category_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if in_use {
                return Err(AppError::StateConflict {
                    current_status: "in_use".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }
            sqlx::query("DELETE FROM categories WHERE id = $1")
                .bind(category_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn create_product<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a ProductInput,
    ) -> BoxFuture<'a, Result<ProductView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            // 编码留空时先用临时唯一值占位，落库后按 id 生成可读编码（C22）。
            let temp = format!("TMP{}", b2b_core::auth::generate_session_token()?);
            let row = sqlx::query(
                r#"
                INSERT INTO products (code, name, category_id, status, detail_html, image_keys)
                VALUES ($1, $2, $3, $4, $5, $6)
                RETURNING id
                "#,
            )
            .bind(input.code.clone().unwrap_or(temp))
            .bind(input.name.trim())
            .bind(input.category_id.get())
            .bind(input.status.as_str())
            .bind(&input.detail_html)
            .bind(&input.image_keys)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_product_conflict)?;
            let product_id = ProductId::new(row.try_get("id").map_err(map_sqlx_error)?);

            if input.code.is_none() {
                sqlx::query("UPDATE products SET code = $2 WHERE id = $1")
                    .bind(product_id.get())
                    .bind(format!("P{:06}", product_id.get()))
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            }

            for sku in &input.skus {
                let temp_sku = format!("TMP{}", b2b_core::auth::generate_session_token()?);
                let sku_row = sqlx::query(
                    r#"
                    INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
                    VALUES ($1, $2, $3, $4, ($5::bigint)::numeric / 1000, 'on')
                    RETURNING id
                    "#,
                )
                .bind(product_id.get())
                .bind(sku.code.clone().unwrap_or(temp_sku))
                .bind(&sku.spec_text)
                .bind(&sku.base_unit)
                // numeric(10,3) kg：千分之一千克的整数入参，用 numeric 精确换算，不引入浮点（AGENTS.md R8）。
                .bind(sku.weight_kg_milli)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sku_conflict)?;
                let sku_id = SkuId::new(sku_row.try_get("id").map_err(map_sqlx_error)?);

                if sku.code.is_none() {
                    sqlx::query("UPDATE skus SET code = $2 WHERE id = $1")
                        .bind(sku_id.get())
                        .bind(format!("S{:06}", sku_id.get()))
                        .execute(&mut **tx)
                        .await
                        .map_err(map_sqlx_error)?;
                }

                for unit in &sku.units {
                    let unit_row = sqlx::query(
                        r#"
                        INSERT INTO sku_units
                          (sku_id, unit_name, factor_to_base, base_price_cent, min_order_qty, sellable, status)
                        VALUES ($1, $2, $3, $4, $5, $6, 'on')
                        RETURNING id
                        "#,
                    )
                    .bind(sku_id.get())
                    .bind(unit.unit_name.trim())
                    .bind(unit.factor_to_base)
                    .bind(unit.base_price_cent)
                    .bind(unit.min_order_qty)
                    .bind(unit.sellable)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_unit_conflict)?;
                    let sku_unit_id: i64 = unit_row.try_get("id").map_err(map_sqlx_error)?;
                    for level in &sku.level_prices {
                        upsert_level_price(tx, SkuUnitId::new(sku_unit_id), level).await?;
                    }
                }
            }

            load_product(tx, product_id)
                .await?
                .ok_or(AppError::NotFound)
        })
    }

    fn update_product<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        product_id: ProductId,
        input: &'a ProductUpdateInput,
    ) -> BoxFuture<'a, Result<ProductView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let existing = load_product(tx, product_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let category_exists: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM categories WHERE id = $1)")
                    .bind(input.category_id.get())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if !category_exists {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "category_id",
                    "分类不存在",
                )]));
            }

            let code = match input.code.as_deref().map(str::trim) {
                Some(next) if !next.is_empty() && next != existing.code => {
                    let auto_code = format!("P{:06}", product_id.get());
                    if existing.code != auto_code {
                        return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                            "code",
                            "商品编号仅允许修改一次",
                        )]));
                    }
                    next.to_owned()
                }
                _ => existing.code.clone(),
            };
            let status = input.status.unwrap_or(existing.status);
            let detail_html = input
                .detail_html
                .as_deref()
                .map_or_else(|| existing.detail_html.clone(), str::to_owned);
            let image_keys = input
                .image_keys
                .clone()
                .unwrap_or_else(|| existing.image_keys.clone());

            sqlx::query(
                r#"
                UPDATE products
                   SET code = $2, name = $3, category_id = $4, status = $5,
                       detail_html = $6, image_keys = $7, updated_at = now()
                 WHERE id = $1
                "#,
            )
            .bind(product_id.get())
            .bind(&code)
            .bind(input.name.trim())
            .bind(input.category_id.get())
            .bind(status.as_str())
            .bind(&detail_html)
            .bind(&image_keys)
            .execute(&mut **tx)
            .await
            .map_err(map_product_conflict)?;

            if let Some(skus) = &input.skus {
                let mut retained_skus: Vec<i64> = Vec::with_capacity(skus.len());
                for sku in skus {
                    let sku_id = match sku.sku_id {
                        Some(id) => {
                            let belongs: bool = sqlx::query_scalar(
                                "SELECT EXISTS (SELECT 1 FROM skus WHERE id = $1 AND product_id = $2)",
                            )
                            .bind(id.get())
                            .bind(product_id.get())
                            .fetch_one(&mut **tx)
                            .await
                            .map_err(map_sqlx_error)?;
                            if !belongs {
                                return Err(AppError::NotFound);
                            }
                            sqlx::query(
                                r#"
                                UPDATE skus
                                   SET code = COALESCE($2, code),
                                       spec_text = $3,
                                       base_unit = $4,
                                       weight_kg = ($5::bigint)::numeric / 1000,
                                       status = 'on'
                                 WHERE id = $1
                                "#,
                            )
                            .bind(id.get())
                            .bind(sku.code.as_deref().map(str::trim).filter(|c| !c.is_empty()))
                            .bind(&sku.spec_text)
                            .bind(&sku.base_unit)
                            .bind(sku.weight_kg_milli)
                            .execute(&mut **tx)
                            .await
                            .map_err(map_sku_conflict)?;
                            id.get()
                        }
                        None => {
                            let temp = format!("TMP{}", b2b_core::auth::generate_session_token()?);
                            let row = sqlx::query(
                                r#"
                                INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
                                VALUES ($1, $2, $3, $4, ($5::bigint)::numeric / 1000, 'on')
                                RETURNING id
                                "#,
                            )
                            .bind(product_id.get())
                            .bind(
                                sku.code
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|c| !c.is_empty())
                                    .unwrap_or(&temp),
                            )
                            .bind(&sku.spec_text)
                            .bind(&sku.base_unit)
                            .bind(sku.weight_kg_milli)
                            .fetch_one(&mut **tx)
                            .await
                            .map_err(map_sku_conflict)?;
                            let new_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;
                            if sku
                                .code
                                .as_deref()
                                .map(str::trim)
                                .filter(|c| !c.is_empty())
                                .is_none()
                            {
                                sqlx::query("UPDATE skus SET code = $2 WHERE id = $1")
                                    .bind(new_id)
                                    .bind(format!("S{new_id:06}"))
                                    .execute(&mut **tx)
                                    .await
                                    .map_err(map_sqlx_error)?;
                            }
                            new_id
                        }
                    };
                    retained_skus.push(sku_id);

                    let mut retained_units: Vec<i64> = Vec::with_capacity(sku.units.len());
                    for unit in &sku.units {
                        let unit_id = match unit.sku_unit_id {
                            Some(id) => {
                                let belongs: bool = sqlx::query_scalar(
                                    "SELECT EXISTS (SELECT 1 FROM sku_units WHERE id = $1 AND sku_id = $2)",
                                )
                                .bind(id.get())
                                .bind(sku_id)
                                .fetch_one(&mut **tx)
                                .await
                                .map_err(map_sqlx_error)?;
                                if !belongs {
                                    return Err(AppError::NotFound);
                                }
                                sqlx::query(
                                    r#"
                                    UPDATE sku_units
                                       SET unit_name = $2, factor_to_base = $3, base_price_cent = $4,
                                           min_order_qty = $5, sellable = $6, status = 'on'
                                     WHERE id = $1
                                    "#,
                                )
                                .bind(id.get())
                                .bind(unit.unit_name.trim())
                                .bind(unit.factor_to_base)
                                .bind(unit.base_price_cent)
                                .bind(unit.min_order_qty)
                                .bind(unit.sellable)
                                .execute(&mut **tx)
                                .await
                                .map_err(map_unit_conflict)?;
                                id.get()
                            }
                            None => {
                                let row = sqlx::query(
                                    r#"
                                    INSERT INTO sku_units
                                      (sku_id, unit_name, factor_to_base, base_price_cent,
                                       min_order_qty, sellable, status)
                                    VALUES ($1, $2, $3, $4, $5, $6, 'on')
                                    RETURNING id
                                    "#,
                                )
                                .bind(sku_id)
                                .bind(unit.unit_name.trim())
                                .bind(unit.factor_to_base)
                                .bind(unit.base_price_cent)
                                .bind(unit.min_order_qty)
                                .bind(unit.sellable)
                                .fetch_one(&mut **tx)
                                .await
                                .map_err(map_unit_conflict)?;
                                row.try_get("id").map_err(map_sqlx_error)?
                            }
                        };
                        retained_units.push(unit_id);
                        for level in &unit.level_prices {
                            if level.amount_cent.is_some() {
                                upsert_level_price(tx, SkuUnitId::new(unit_id), level).await?;
                            } else {
                                sqlx::query(
                                    "DELETE FROM sku_level_prices WHERE sku_unit_id = $1 AND level_id = $2",
                                )
                                .bind(unit_id)
                                .bind(level.level_id.get())
                                .execute(&mut **tx)
                                .await
                                .map_err(map_sqlx_error)?;
                            }
                        }
                    }
                    sqlx::query(
                        "UPDATE sku_units SET status = 'off'
                          WHERE sku_id = $1 AND NOT (id = ANY($2))",
                    )
                    .bind(sku_id)
                    .bind(&retained_units)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                }
                sqlx::query(
                    "UPDATE skus SET status = 'off'
                      WHERE product_id = $1 AND NOT (id = ANY($2))",
                )
                .bind(product_id.get())
                .bind(&retained_skus)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            load_product(tx, product_id)
                .await?
                .ok_or(AppError::NotFound)
        })
    }

    fn set_product_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        product_id: ProductId,
        status: ProductStatus,
    ) -> BoxFuture<'a, Result<ProductView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected =
                sqlx::query("UPDATE products SET status = $2, updated_at = now() WHERE id = $1")
                    .bind(product_id.get())
                    .bind(status.as_str())
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?
                    .rows_affected();
            if affected == 0 {
                return Err(AppError::NotFound);
            }
            load_product(tx, product_id)
                .await?
                .ok_or(AppError::NotFound)
        })
    }

    fn set_level_price<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_unit_id: SkuUnitId,
        level_id: CustomerLevelId,
        amount_cent: Option<i64>,
        coupon_allowed: bool,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            match amount_cent {
                Some(amount) => {
                    upsert_level_price(
                        tx,
                        sku_unit_id,
                        &LevelPriceInput {
                            level_id,
                            amount_cent: Some(amount),
                            coupon_allowed,
                        },
                    )
                    .await
                }
                None => {
                    // 清空金额 → 删除行，恢复按等级折扣自动计算（C11）。
                    sqlx::query(
                        "DELETE FROM sku_level_prices WHERE sku_unit_id = $1 AND level_id = $2",
                    )
                    .bind(sku_unit_id.get())
                    .bind(level_id.get())
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    Ok(())
                }
            }
        })
    }

    fn find_sku_unit<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
        unit_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<SkuUnitRef>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT su.id, s.id AS sku_id, s.code, su.unit_name,
                       su.factor_to_base::bigint AS factor_to_base, su.base_price_cent
                  FROM sku_units su
                  JOIN skus s ON s.id = su.sku_id
                 WHERE s.code = $1 AND su.unit_name = $2
                "#,
            )
            .bind(sku_code)
            .bind(unit_name)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref()
                .map(|row| {
                    Ok(SkuUnitRef {
                        sku_unit_id: SkuUnitId::new(row.try_get("id").map_err(map_sqlx_error)?),
                        sku_id: SkuId::new(row.try_get("sku_id").map_err(map_sqlx_error)?),
                        sku_code: row.try_get("code").map_err(map_sqlx_error)?,
                        unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                        factor_to_base: row.try_get("factor_to_base").map_err(map_sqlx_error)?,
                        base_price_cent: row.try_get("base_price_cent").map_err(map_sqlx_error)?,
                    })
                })
                .transpose()
        })
    }

    fn sku_units_by_ids<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_unit_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<SkuUnitRef>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if sku_unit_ids.is_empty() {
                return Ok(Vec::new());
            }
            let rows = sqlx::query(
                r#"
                SELECT su.id, s.id AS sku_id, s.code, su.unit_name,
                       su.factor_to_base::bigint AS factor_to_base, su.base_price_cent
                  FROM sku_units su
                  JOIN skus s ON s.id = su.sku_id
                 WHERE su.id = ANY($1)
                 ORDER BY su.id
                "#,
            )
            .bind(sku_unit_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(SkuUnitRef {
                        sku_unit_id: SkuUnitId::new(row.try_get("id").map_err(map_sqlx_error)?),
                        sku_id: SkuId::new(row.try_get("sku_id").map_err(map_sqlx_error)?),
                        sku_code: row.try_get("code").map_err(map_sqlx_error)?,
                        unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                        factor_to_base: row.try_get("factor_to_base").map_err(map_sqlx_error)?,
                        base_price_cent: row.try_get("base_price_cent").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn find_category_by_name<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        parent_id: Option<CategoryId>,
        name: &'a str,
    ) -> BoxFuture<'a, Result<Option<CategoryId>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let id: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM categories WHERE name = $1 AND parent_id IS NOT DISTINCT FROM $2",
            )
            .bind(name)
            .bind(parent_id.map(CategoryId::get))
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(id.map(CategoryId::new))
        })
    }

    fn find_product_by_code<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<ProductId>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let id: Option<i64> = sqlx::query_scalar("SELECT id FROM products WHERE code = $1")
                .bind(code)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(id.map(ProductId::new))
        })
    }

    fn warehouses<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<WarehouseView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT id, code, name, is_default
                  FROM warehouses
                 WHERE status = 'active'
                 ORDER BY is_default DESC, id
                "#,
            )
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut views = Vec::with_capacity(rows.len());
            for row in &rows {
                views.push(WarehouseView {
                    warehouse_id: row.try_get("id").map_err(map_sqlx_error)?,
                    code: row.try_get("code").map_err(map_sqlx_error)?,
                    name: row.try_get("name").map_err(map_sqlx_error)?,
                    is_default: row.try_get("is_default").map_err(map_sqlx_error)?,
                });
            }
            Ok(views)
        })
    }

    fn sku_statuses<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::SkuStatusRef>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if sku_ids.is_empty() {
                return Ok(Vec::new());
            }
            let rows = sqlx::query(
                r#"
                SELECT s.id, s.code, s.status, p.status AS product_status
                  FROM skus s
                  JOIN products p ON p.id = s.product_id
                 WHERE s.id = ANY($1)
                 ORDER BY s.id
                "#,
            )
            .bind(sku_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(b2b_modules::SkuStatusRef {
                        sku_id: row.try_get("id").map_err(map_sqlx_error)?,
                        code: row.try_get("code").map_err(map_sqlx_error)?,
                        status: row.try_get("status").map_err(map_sqlx_error)?,
                        product_status: row.try_get("product_status").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn skus_in_category<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        category_id: i64,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::SkuStatusRef>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT s.id, s.code, s.status, p.status AS product_status
                  FROM skus s
                  JOIN products p ON p.id = s.product_id
                 WHERE p.category_id = $1
                 ORDER BY s.id
                "#,
            )
            .bind(category_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(b2b_modules::SkuStatusRef {
                        sku_id: row.try_get("id").map_err(map_sqlx_error)?,
                        code: row.try_get("code").map_err(map_sqlx_error)?,
                        status: row.try_get("status").map_err(map_sqlx_error)?,
                        product_status: row.try_get("product_status").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }
}

async fn upsert_level_price(
    tx: &mut sqlx::Transaction<'static, Postgres>,
    sku_unit_id: SkuUnitId,
    level: &LevelPriceInput,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        INSERT INTO sku_level_prices (sku_unit_id, level_id, amount_cent, coupon_allowed)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (sku_unit_id, level_id) DO UPDATE SET
          amount_cent = EXCLUDED.amount_cent,
          coupon_allowed = EXCLUDED.coupon_allowed
        "#,
    )
    .bind(sku_unit_id.get())
    .bind(level.level_id.get())
    .bind(level.amount_cent)
    .bind(level.coupon_allowed)
    .execute(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

fn push_product_filters(builder: &mut QueryBuilder<'_, Postgres>, filter: &ProductFilter) {
    if let Some(category_id) = filter.category_id {
        // 一级分类同时命中其二级分类下的商品。
        builder
            .push(" AND (p.category_id = ")
            .push_bind(category_id.get())
            .push(" OR p.category_id IN (SELECT id FROM categories WHERE parent_id = ")
            .push_bind(category_id.get())
            .push("))");
    }
    if let Some(keyword) = filter
        .keyword
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        let pattern = format!("%{keyword}%");
        builder
            .push(" AND (p.name ILIKE ")
            .push_bind(pattern.clone())
            .push(" OR p.code ILIKE ")
            .push_bind(pattern)
            .push(")");
    }
    if let Some(ids) = filter.ids.as_deref() {
        builder
            .push(" AND p.id = ANY(")
            .push_bind(ids.to_vec())
            .push("::bigint[])");
    }
    if filter.only_on_sale {
        builder.push(" AND p.status = 'on'");
    }
    if let Some(status) = filter.status.as_deref() {
        builder
            .push(" AND p.status = ")
            .push_bind(status.to_owned());
    }
}

async fn load_product(
    tx: &mut sqlx::Transaction<'static, Postgres>,
    product_id: ProductId,
) -> Result<Option<ProductView>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT p.id, p.code, p.name, p.category_id, c.name AS category_name,
               p.status, p.image_keys, p.detail_html
          FROM products p
          JOIN categories c ON c.id = p.category_id
         WHERE p.id = $1
        "#,
    )
    .bind(product_id.get())
    .fetch_optional(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };

    let sku_rows = sqlx::query(
        r#"
        SELECT id, code, spec_text, base_unit, (weight_kg * 1000)::bigint AS weight_kg_milli,
               status
          FROM skus
         WHERE product_id = $1
         ORDER BY id
        "#,
    )
    .bind(product_id.get())
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;

    let sku_ids: Vec<i64> = sku_rows
        .iter()
        .map(|row| row.try_get("id").map_err(map_sqlx_error))
        .collect::<Result<_, _>>()?;

    let unit_rows = sqlx::query(
        r#"
        SELECT id, sku_id, unit_name, factor_to_base::bigint AS factor_to_base,
               base_price_cent, min_order_qty::bigint AS min_order_qty,
               sellable, status
          FROM sku_units
         WHERE sku_id = ANY($1)
         ORDER BY sku_id, factor_to_base
        "#,
    )
    .bind(&sku_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;

    let unit_ids: Vec<i64> = unit_rows
        .iter()
        .map(|row| row.try_get("id").map_err(map_sqlx_error))
        .collect::<Result<_, _>>()?;
    let level_rows = if unit_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query(
            r#"
            SELECT sku_unit_id, level_id, amount_cent, coupon_allowed
              FROM sku_level_prices
             WHERE sku_unit_id = ANY($1)
             ORDER BY sku_unit_id, level_id
            "#,
        )
        .bind(&unit_ids)
        .fetch_all(&mut **tx)
        .await
        .map_err(map_sqlx_error)?
    };
    let mut levels_by_unit: std::collections::HashMap<i64, Vec<LevelPriceView>> =
        std::collections::HashMap::new();
    for row in &level_rows {
        let unit_id: i64 = row.try_get("sku_unit_id").map_err(map_sqlx_error)?;
        let level_id: i64 = row.try_get("level_id").map_err(map_sqlx_error)?;
        levels_by_unit
            .entry(unit_id)
            .or_default()
            .push(LevelPriceView {
                level_id: CustomerLevelId::new(level_id),
                amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
                coupon_allowed: row.try_get("coupon_allowed").map_err(map_sqlx_error)?,
            });
    }

    let mut units_by_sku: std::collections::HashMap<i64, Vec<SkuUnitView>> =
        std::collections::HashMap::new();
    for row in &unit_rows {
        let sku_id: i64 = row.try_get("sku_id").map_err(map_sqlx_error)?;
        let unit_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;
        units_by_sku.entry(sku_id).or_default().push(SkuUnitView {
            sku_unit_id: SkuUnitId::new(unit_id),
            unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
            factor_to_base: row.try_get("factor_to_base").map_err(map_sqlx_error)?,
            base_price_cent: row.try_get("base_price_cent").map_err(map_sqlx_error)?,
            min_order_qty: row.try_get("min_order_qty").map_err(map_sqlx_error)?,
            sellable: row.try_get("sellable").map_err(map_sqlx_error)?,
            on_sale: row.try_get::<String, _>("status").map_err(map_sqlx_error)? == "on",
            level_prices: levels_by_unit.remove(&unit_id).unwrap_or_default(),
        });
    }

    let mut skus = Vec::with_capacity(sku_rows.len());
    for row in &sku_rows {
        let sku_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;
        skus.push(SkuView {
            sku_id: SkuId::new(sku_id),
            code: row.try_get("code").map_err(map_sqlx_error)?,
            spec_text: row.try_get("spec_text").map_err(map_sqlx_error)?,
            base_unit: row.try_get("base_unit").map_err(map_sqlx_error)?,
            weight_kg_milli: row.try_get("weight_kg_milli").map_err(map_sqlx_error)?,
            on_sale: row.try_get::<String, _>("status").map_err(map_sqlx_error)? == "on",
            units: units_by_sku.remove(&sku_id).unwrap_or_default(),
        });
    }

    let status_raw: String = row.try_get("status").map_err(map_sqlx_error)?;
    let status = ProductStatus::from_literal(&status_raw)
        .ok_or_else(|| AppError::Internal(format!("未知商品状态：{status_raw}")))?;

    Ok(Some(ProductView {
        product_id,
        code: row.try_get("code").map_err(map_sqlx_error)?,
        name: row.try_get("name").map_err(map_sqlx_error)?,
        category_id: CategoryId::new(row.try_get("category_id").map_err(map_sqlx_error)?),
        category_name: row.try_get("category_name").map_err(map_sqlx_error)?,
        status,
        image_keys: row.try_get("image_keys").map_err(map_sqlx_error)?,
        detail_html: row.try_get("detail_html").map_err(map_sqlx_error)?,
        skus,
    }))
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code == "23505")
}

fn map_category_conflict(err: sqlx::Error) -> AppError {
    if is_unique_violation(&err) {
        return AppError::Validation(vec![b2b_core::FieldError::new(
            "name",
            "同一层级下分类名称不可重复",
        )]);
    }
    map_sqlx_error(err)
}

fn map_product_conflict(err: sqlx::Error) -> AppError {
    if is_unique_violation(&err) {
        return AppError::Validation(vec![b2b_core::FieldError::new(
            "code",
            "商品编码已存在；允许指定旧编码但冲突不覆盖",
        )]);
    }
    map_sqlx_error(err)
}

fn map_sku_conflict(err: sqlx::Error) -> AppError {
    if is_unique_violation(&err) {
        return AppError::Validation(vec![b2b_core::FieldError::new(
            "sku_code",
            "规格编码已存在，不同规格编码不可重复",
        )]);
    }
    map_sqlx_error(err)
}

fn map_unit_conflict(err: sqlx::Error) -> AppError {
    if is_unique_violation(&err) {
        return AppError::Validation(vec![b2b_core::FieldError::new(
            "units",
            "同一规格的销售单位或换算倍数不可重复",
        )]);
    }
    map_sqlx_error(err)
}
