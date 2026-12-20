//! Read-only MCP tools (docs/MCP.md §3, scope `read`).
//!
//! Every tool here reuses the same services the REST handlers use, so a filter,
//! a soft-delete rule or a timezone decision can never differ between the UI and
//! an agent. Responses are compact JSON: list rows (`*Summary`), never whole
//! BSON documents.

use rmcp::RoleServer;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::{self, JsonSchema};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, tool, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::super::server::CrmServer;
use crate::domain::activities::{
    ActivityFilters, ActivityService, ActivityStatus, CalendarService,
};
use crate::domain::business_lines::BusinessLineService;
use crate::domain::companies::timeline::{self, Scope as TimelineScope};
use crate::domain::companies::{CompanyFilters, CompanyService};
use crate::domain::contacts::{ContactFilters, ContactService};
use crate::domain::deals::{DealFilters, PipelineFilters, PipelineService};
use crate::error::AppError;
use crate::mcp::context::McpContext;
use crate::mcp::convert::{clamp_limit, fail, ok, resolve_business_line, was_truncated};

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

/// `crm_search`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// Text to look for in names, domains, emails and deal titles.
    pub query: String,
    /// `companies`, `contacts`, `deals` or `all` (default).
    pub entity: Option<String>,
    /// Maximum results **per entity** (default 10, cap 50).
    pub limit: Option<u32>,
}

/// `crm_get_company`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CompanyIdArgs {
    /// Company id (`_id`, a UUIDv7 string).
    pub company_id: String,
}

/// `crm_list_companies`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListCompaniesArgs {
    /// Free text: name, legal name or domain.
    pub query: Option<String>,
    /// `prospect`, `client`, `past`, `partner` or `other`.
    pub relationship: Option<String>,
    /// Business line id or slug.
    pub business_line: Option<String>,
    /// Owner user id.
    pub owner: Option<String>,
    /// Page size (default 25, cap 50).
    pub limit: Option<u32>,
    /// Keyset cursor returned by a previous call.
    pub cursor: Option<String>,
}

/// `crm_get_contact`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ContactIdArgs {
    /// Contact id (`_id`, a UUIDv7 string).
    pub contact_id: String,
}

/// `crm_list_contacts`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListContactsArgs {
    /// Restrict to the contacts of this company.
    pub company_id: Option<String>,
    /// Free text: name or email.
    pub query: Option<String>,
    /// `active`, `left` or `do_not_contact`.
    pub status: Option<String>,
    /// Page size (default 25, cap 50).
    pub limit: Option<u32>,
    /// Keyset cursor returned by a previous call.
    pub cursor: Option<String>,
}

/// `crm_agenda`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct AgendaArgs {
    /// First day, `YYYY-MM-DD` (team timezone).
    pub from: String,
    /// Last day, `YYYY-MM-DD` (inclusive).
    pub to: String,
    /// Include activities already done (default false).
    pub include_done: Option<bool>,
}

/// `crm_next_actions`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct NextActionsArgs {
    /// Maximum rows (default 20, cap 50).
    pub limit: Option<u32>,
    /// Days ahead to include (default 30).
    pub horizon_days: Option<i64>,
    /// Include tasks already overdue (default true).
    pub include_overdue: Option<bool>,
    /// Owner user id.
    pub owner: Option<String>,
    /// Restrict to this company.
    pub company_id: Option<String>,
}

/// `crm_pipeline`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct PipelineArgs {
    /// Business line id or slug.
    pub business_line: Option<String>,
    /// Owner user id.
    pub owner: Option<String>,
    /// Include the `won` and `lost` columns (default false).
    pub include_closed: Option<bool>,
}

/// `crm_company_timeline`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TimelineArgs {
    /// Company id.
    pub company_id: String,
    /// Maximum rows (default 20, cap 50).
    pub limit: Option<u32>,
    /// Keyset cursor returned by a previous call.
    pub cursor: Option<String>,
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

#[tool_router(router = read_tool_router, vis = "pub")]
impl CrmServer {
    #[tool(
        description = "Search companies, contacts and deals by free text. Returns \
                       {id, label, sublabel, url} rows grouped by entity."
    )]
    pub async fn crm_search(
        &self,
        Parameters(args): Parameters<SearchArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(match search(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(
        description = "Company card: summary, contacts, open pipeline deals, the next \
                       action and the last activities."
    )]
    pub async fn crm_get_company(
        &self,
        Parameters(args): Parameters<CompanyIdArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(match company_card(&ctx, &args.company_id).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Paginated company list with optional filters.")]
    pub async fn crm_list_companies(
        &self,
        Parameters(args): Parameters<ListCompaniesArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(match list_companies(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Contact card with its company and last activities.")]
    pub async fn crm_get_contact(
        &self,
        Parameters(args): Parameters<ContactIdArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(match contact_card(&ctx, &args.contact_id).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Paginated contact list with optional filters.")]
    pub async fn crm_list_contacts(
        &self,
        Parameters(args): Parameters<ListContactsArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(match list_contacts(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(
        description = "Agenda between two days (team timezone): activities grouped by \
                       day plus counters."
    )]
    pub async fn crm_agenda(
        &self,
        Parameters(args): Parameters<AgendaArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(match agenda(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Open tasks ordered by due date with a bucket \
                       (overdue/today/this_week/later).")]
    pub async fn crm_next_actions(
        &self,
        Parameters(args): Parameters<NextActionsArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(match next_actions(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Pipeline columns with per-stage count and value by currency.")]
    pub async fn crm_pipeline(
        &self,
        Parameters(args): Parameters<PipelineArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(match pipeline(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Active business line catalog (id, slug, name, color).")]
    pub async fn crm_business_lines(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(
            match BusinessLineService::from_db(&ctx.state.db)
                .list(false)
                .await
            {
                Ok(lines) => ok(json!({ "items": lines })),
                Err(error) => fail(error),
            },
        )
    }

    #[tool(description = "Company timeline: interactions and tasks, newest first.")]
    pub async fn crm_company_timeline(
        &self,
        Parameters(args): Parameters<TimelineArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        Ok(match company_timeline(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }
}

// ---------------------------------------------------------------------------
// Implementations
// ---------------------------------------------------------------------------

async fn search(ctx: &McpContext, args: SearchArgs) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let limit = clamp_limit(args.limit, 10);
    let entity = args
        .entity
        .as_deref()
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "all".to_owned());
    let query = args.query.trim().to_owned();

    let mut companies = Vec::new();
    let mut contacts = Vec::new();
    let mut deals = Vec::new();

    if matches!(entity.as_str(), "all" | "companies") {
        let page = CompanyService::from_db(db)
            .list_with_filters(CompanyFilters {
                q: Some(query.clone()),
                limit: Some(limit),
                ..CompanyFilters::default()
            })
            .await?;
        companies = page
            .items
            .iter()
            .map(|row| {
                json!({
                    "id": row.id,
                    "label": row.name,
                    "sublabel": row.domain,
                    "url": format!("/companies/{}", row.id),
                })
            })
            .collect();
    }

    if matches!(entity.as_str(), "all" | "contacts") {
        let page = ContactService::from_db(db)
            .list_with_filters(ContactFilters {
                q: Some(query.clone()),
                limit: Some(limit),
                ..ContactFilters::default()
            })
            .await?;
        contacts = page
            .items
            .iter()
            .map(|row| {
                json!({
                    "id": row.id,
                    "label": row.full_name,
                    "sublabel": row.email,
                    "url": format!("/contacts/{}", row.id),
                })
            })
            .collect();
    }

    if matches!(entity.as_str(), "all" | "deals") {
        let page = crate::domain::deals::DealService::from_db(db)
            .list_with_filters(DealFilters {
                q: Some(query.clone()),
                limit: Some(limit),
                ..DealFilters::default()
            })
            .await?;
        deals = page
            .items
            .iter()
            .map(|row| {
                json!({
                    "id": row.id,
                    "label": row.title,
                    "sublabel": row.stage.as_str(),
                    "url": format!("/deals/{}", row.id),
                })
            })
            .collect();
    }

    Ok(json!({
        "query": query,
        "companies": companies,
        "contacts": contacts,
        "deals": deals,
        "searched_entities": entity,
        "truncated": was_truncated(args.limit),
    }))
}

async fn company_card(ctx: &McpContext, company_id: &str) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let company = CompanyService::from_db(db).get(company_id).await?;

    let contacts = ContactService::from_db(db)
        .list_by_company(&company.id, None, clamp_limit(None, 20))
        .await?
        .iter()
        .map(|contact| {
            json!({
                "id": contact.id,
                "full_name": contact.full_name,
                "email": contact.email,
                "phone": contact.phone,
                "job_title": contact.job_title,
                "status": contact.status.as_str(),
            })
        })
        .collect::<Vec<_>>();

    let deals = crate::domain::deals::DealService::from_db(db)
        .list_with_filters(DealFilters {
            company_id: Some(company.id.clone()),
            limit: Some(clamp_limit(None, 10)),
            ..DealFilters::default()
        })
        .await?
        .items;

    let recent = ActivityService::from_db(db)
        .list_with_filters(ActivityFilters {
            company_id: Some(company.id.clone()),
            limit: Some(clamp_limit(None, 10)),
            ..ActivityFilters::default()
        })
        .await?
        .items;

    let next_action = CalendarService::from_db(db)
        .next_actions(1, 90, true, None, Some(&company.id))
        .await?
        .into_iter()
        .next();

    Ok(json!({
        "company": crate::domain::companies::CompanySummary::from_company(&company),
        "contacts": contacts,
        "deals": deals,
        "next_action": next_action,
        "recent_activities": recent,
    }))
}

async fn list_companies(ctx: &McpContext, args: ListCompaniesArgs) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let business_line_id = match args.business_line.as_deref().map(str::trim) {
        Some(reference) if !reference.is_empty() => {
            Some(resolve_business_line(db, reference).await?)
        }
        _ => None,
    };
    let limit = clamp_limit(args.limit, 25);
    let page = CompanyService::from_db(db)
        .list_with_filters(CompanyFilters {
            q: args.query,
            relationship: args.relationship,
            business_line_id,
            owner_id: args.owner,
            limit: Some(limit),
            cursor: args.cursor,
            ..CompanyFilters::default()
        })
        .await?;

    Ok(json!({
        "items": page.items,
        "next_cursor": page.next_cursor,
        "total": page.total,
        "truncated": was_truncated(args.limit),
    }))
}

async fn contact_card(ctx: &McpContext, contact_id: &str) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let contact = ContactService::from_db(db).get(contact_id).await?;
    let company = match contact.company_id.as_deref() {
        Some(id) => Some(CompanyService::from_db(db).get(id).await?),
        None => None,
    };
    let recent = ActivityService::from_db(db)
        .list_with_filters(ActivityFilters {
            contact_id: Some(contact.id.clone()),
            limit: Some(clamp_limit(None, 10)),
            ..ActivityFilters::default()
        })
        .await?
        .items;

    Ok(json!({
        "contact": crate::domain::contacts::ContactSummary::from_contact(&contact),
        "company": company
            .as_ref()
            .map(crate::domain::companies::CompanySummary::from_company),
        "recent_activities": recent,
    }))
}

async fn list_contacts(ctx: &McpContext, args: ListContactsArgs) -> Result<Value, AppError> {
    let limit = clamp_limit(args.limit, 25);
    let page = ContactService::from_db(&ctx.state.db)
        .list_with_filters(ContactFilters {
            q: args.query,
            company_id: args.company_id,
            status: args.status,
            limit: Some(limit),
            cursor: args.cursor,
            ..ContactFilters::default()
        })
        .await?;

    Ok(json!({
        "items": page.items,
        "next_cursor": page.next_cursor,
        "total": page.total,
        "truncated": was_truncated(args.limit),
    }))
}

async fn agenda(ctx: &McpContext, args: AgendaArgs) -> Result<Value, AppError> {
    let from = parse_day("from", &args.from)?;
    let to = parse_day("to", &args.to)?;
    let calendar = CalendarService::from_db(&ctx.state.db)
        .range_with(from, to, false)
        .await?;

    let include_done = args.include_done.unwrap_or(false);
    let days = calendar
        .days
        .into_iter()
        .map(|(day, items)| {
            let items = items
                .into_iter()
                .filter(|item| include_done || item.status != ActivityStatus::Done)
                .collect::<Vec<_>>();
            (day, items)
        })
        .collect::<BTreeMap<_, _>>();

    Ok(json!({
        "range": calendar.range,
        "days": days,
        "counters": calendar.counters,
        "include_done": include_done,
    }))
}

async fn next_actions(ctx: &McpContext, args: NextActionsArgs) -> Result<Value, AppError> {
    let limit = clamp_limit(args.limit, 20);
    let rows = CalendarService::from_db(&ctx.state.db)
        .next_actions(
            limit,
            args.horizon_days.unwrap_or(30),
            args.include_overdue.unwrap_or(true),
            args.owner.as_deref(),
            args.company_id.as_deref(),
        )
        .await?;

    Ok(json!({
        "items": rows,
        "truncated": was_truncated(args.limit),
    }))
}

async fn pipeline(ctx: &McpContext, args: PipelineArgs) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let business_line_id = match args.business_line.as_deref().map(str::trim) {
        Some(reference) if !reference.is_empty() => {
            Some(resolve_business_line(db, reference).await?)
        }
        _ => None,
    };
    let response = PipelineService::from_db(db)
        .build(PipelineFilters {
            business_line_id,
            owner_id: args.owner,
        })
        .await?;

    let include_closed = args.include_closed.unwrap_or(false);
    let mut columns = Vec::new();
    for column in response.columns {
        let closed = column.stage.is_closed();
        if closed && !include_closed {
            continue;
        }
        columns.push(json!({
            "stage": column.stage.as_str(),
            "count": column.count,
            "value_by_currency": column.value_by_currency,
            "items": column.items,
        }));
    }

    Ok(json!({
        "columns": columns,
        "closed_columns_omitted": !include_closed,
    }))
}

async fn company_timeline(ctx: &McpContext, args: TimelineArgs) -> Result<Value, AppError> {
    let (limit, cursor) = crate::domain::companies::TimelineFilters {
        limit: Some(clamp_limit(args.limit, 20)),
        cursor: args.cursor,
    }
    .into_query()?;
    let response = timeline::response(
        &ctx.state.db,
        &TimelineScope::Company(args.company_id),
        limit,
        cursor.as_ref(),
    )
    .await?;

    Ok(json!({
        "items": response.items,
        "next_cursor": response.next_cursor,
        "total": response.total,
        "truncated": was_truncated(args.limit),
    }))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn parse_day(field: &'static str, raw: &str) -> Result<chrono::NaiveDate, AppError> {
    chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").map_err(|_| {
        AppError::new(
            "validation_failed",
            axum::http::StatusCode::BAD_REQUEST,
            format!("{field} debe ser YYYY-MM-DD (llegó «{raw}»)"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_clamped_to_fifty() {
        assert_eq!(clamp_limit(Some(10), 25), 10);
        assert_eq!(clamp_limit(Some(999), 25), 50);
        assert!(was_truncated(Some(999)));
        assert!(!was_truncated(Some(50)));
    }

    #[test]
    fn day_parsing_rejects_free_text() {
        assert!(parse_day("from", "2026-11-27").is_ok());
        let error = parse_day("from", "mañana").expect_err("free text must fail");
        assert_eq!(error.code, "validation_failed");
    }
}
