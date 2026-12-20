//! Write MCP tools (docs/MCP.md §4, scope `write`).
//!
//! Attribution rules, applied to every tool in this file:
//!
//! - The acting identity is the **credential** (`ApiKeyAuth::key_id`): the
//!   domain records `actor_kind: "api_key"` and `actor_id` = id de la llave,
//!   que es lo que docs/MCP.md §7 fija. El `user_id` del agente viaja en la
//!   respuesta (`actor.agent_user_id`) para poder—who—usó la llave.
//! - Nothing here writes directly to MongoDB: every mutation goes through the
//!   same service the REST handler uses, so business rules (relationship
//!   transitions, soft deletes, required fields, `do_not_contact`) cannot be
//!   bypassed by an agent.

use rmcp::RoleServer;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::{self, JsonSchema};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, tool, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};

use axum::http::StatusCode;

use super::super::server::CrmServer;
use crate::auth::extractors::Scope;
use crate::domain::activities::{
    ActivityService, ActivityType, ActorKind, CompleteActivity, CreateActivity, Kind, NextAction,
    RescheduleActivity,
};
use crate::domain::companies::{CompanyService, CreateCompany, UpdateCompany};
use crate::domain::contacts::{ContactService, ContactStatus, CreateContact, UpdateContact};
use crate::domain::deals::{CreateDeal, DealService, Stage, UpdateDeal};
use crate::error::AppError;
use crate::mcp::context::McpContext;
use crate::mcp::convert::{fail, ok, require, resolve_business_line};

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

/// `crm_create_company`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateCompanyArgs {
    /// Commercial name; required.
    pub name: String,
    pub legal_name: Option<String>,
    /// Domain or URL; normalised to a host.
    pub domain: Option<String>,
    pub website: Option<String>,
    pub industry: Option<String>,
    pub size: Option<String>,
    pub country: Option<String>,
    pub city: Option<String>,
    pub address: Option<String>,
    pub postal_code: Option<String>,
    pub phone: Option<String>,
    /// `prospect`, `client`, `past`, `partner` or `other`.
    pub relationship: Option<String>,
    /// Business line names, slugs or ids; the first one becomes the primary.
    pub business_lines: Option<Vec<String>>,
    pub owner_id: Option<String>,
    /// Defaults to `manual`.
    pub source: Option<String>,
    pub tags: Option<Vec<String>>,
    pub notes: Option<String>,
}

/// Fields `crm_update_company` accepts.
///
/// Unknown fields are rejected (`deny_unknown_fields`), never ignored.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompanyPatch {
    pub name: Option<String>,
    pub legal_name: Option<String>,
    pub domain: Option<String>,
    pub website: Option<String>,
    pub industry: Option<String>,
    pub size: Option<String>,
    pub country: Option<String>,
    pub city: Option<String>,
    pub address: Option<String>,
    pub postal_code: Option<String>,
    pub phone: Option<String>,
    /// `prospect`, `client`, `past`, `partner` or `other`.
    pub relationship: Option<String>,
    /// Replaces the whole set of business lines.
    pub business_lines: Option<Vec<String>>,
    pub owner_id: Option<String>,
    pub source: Option<String>,
    pub tags: Option<Vec<String>>,
    pub notes: Option<String>,
}

/// `crm_update_company`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateCompanyArgs {
    /// Company id.
    pub company_id: String,
    /// Fields to change.
    pub patch: CompanyPatch,
}

/// `crm_create_contact`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateContactArgs {
    pub first_name: String,
    pub last_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub mobile: Option<String>,
    pub job_title: Option<String>,
    /// Company id; omit for an orphan contact.
    pub company_id: Option<String>,
    /// `decision_maker`, `champion`, `influencer`, `gatekeeper`, `user`, `other`.
    pub role_in_company: Option<String>,
    pub is_primary: Option<bool>,
    pub linkedin: Option<String>,
    pub locale: Option<String>,
    /// `active`, `left` or `do_not_contact`.
    pub status: Option<String>,
    pub tags: Option<Vec<String>>,
    pub notes: Option<String>,
    /// Defaults to `manual`.
    pub source: Option<String>,
}

/// `crm_update_contact`.
///
/// Solo cambia lo que venga en `patch`; un campo ausente no se toca. No expone
/// `consent` ni `external_ids`: el consentimiento es una decisión humana y la
/// procedencia la escribe el importador, no un agente.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactPatch {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub mobile: Option<String>,
    pub job_title: Option<String>,
    pub company_id: Option<String>,
    /// `decision_maker`, `champion`, `influencer`, `gatekeeper`, `user`, `other`.
    pub role_in_company: Option<String>,
    pub is_primary: Option<bool>,
    pub linkedin: Option<String>,
    pub locale: Option<String>,
    /// `active`, `left` o `do_not_contact`.
    pub status: Option<String>,
    pub tags: Option<Vec<String>>,
    pub notes: Option<String>,
}

/// `crm_update_contact`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateContactArgs {
    /// Contact id.
    pub contact_id: String,
    /// Fields to change.
    pub patch: ContactPatch,
}

/// `crm_log_interaction`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LogInteractionArgs {
    /// Short title; required.
    pub title: String,
    /// `call`, `email`, `meeting`, `visit`, `whatsapp`, `note` or `other`.
    pub activity_type: String,
    /// ISO-8601 timestamp; defaults to now.
    pub occurred_at: Option<String>,
    pub company_id: Option<String>,
    pub contact_ids: Option<Vec<String>>,
    pub deal_id: Option<String>,
    /// Business line name, slug or id.
    pub business_line: Option<String>,
    pub owner_id: Option<String>,
    pub summary: Option<String>,
    /// `positive`, `neutral`, `negative` or `no_answer`.
    pub outcome: Option<String>,
    /// Minutes the interaction lasted.
    pub duration_min: Option<i32>,
}

/// `crm_schedule_task`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScheduleTaskArgs {
    /// Short title; required.
    pub title: String,
    /// ISO-8601 due date; required for a task.
    pub due_at: String,
    /// `call`, `email`, `meeting`, `visit`, `whatsapp`, `note` or `other`.
    pub activity_type: Option<String>,
    /// `low`, `normal` or `high`.
    pub priority: Option<String>,
    pub company_id: Option<String>,
    pub contact_ids: Option<Vec<String>>,
    pub deal_id: Option<String>,
    /// Business line name, slug or id.
    pub business_line: Option<String>,
    pub owner_id: Option<String>,
    pub summary: Option<String>,
    /// ISO-8601 reminder date.
    pub remind_at: Option<String>,
}

/// `crm_complete_task`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CompleteTaskArgs {
    /// Task id.
    pub task_id: String,
    /// Free text with the result.
    pub completion_outcome: Option<String>,
    /// Follow-up task created in the same context.
    pub next_action: Option<NextActionArgs>,
}

/// Follow-up task of `crm_complete_task`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct NextActionArgs {
    /// Title of the new task; required.
    pub title: String,
    /// Channel of the new task.
    pub activity_type: String,
    /// ISO-8601 due date; required.
    pub due_at: String,
    pub summary: Option<String>,
    /// `low`, `normal` or `high`.
    pub priority: Option<String>,
    pub owner_id: Option<String>,
    pub remind_at: Option<String>,
}

/// `crm_reschedule_task`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct RescheduleTaskArgs {
    /// Task id.
    pub task_id: String,
    /// New ISO-8601 due date.
    pub due_at: String,
    /// Why it moves; stored in the event meta.
    pub reason: Option<String>,
}

/// `crm_create_deal`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateDealArgs {
    /// Visible title; required.
    pub title: String,
    /// Company id; required.
    pub company_id: String,
    /// Business line name, slug or id; required.
    pub business_line: String,
    /// Amount as a decimal string (`"14500.00"`), not a JSON number.
    pub value: Option<String>,
    /// ISO-4217; defaults to `EUR`.
    pub currency: Option<String>,
    /// 0–100; the stage default is used when omitted.
    pub probability: Option<i32>,
    /// `YYYY-MM-DD`.
    pub expected_close_date: Option<String>,
    pub owner_id: Option<String>,
    pub primary_contact_id: Option<String>,
    /// Initial stage; defaults to `new`.
    pub stage: Option<String>,
    /// Mandatory when the initial stage is `lost`.
    pub lost_reason: Option<String>,
    /// Defaults to `manual`.
    pub source: Option<String>,
}

/// `crm_move_deal`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct MoveDealArgs {
    /// Deal id.
    pub deal_id: String,
    /// Target stage: `new`, `contacted`, `qualified`, `proposal`, `won` or `lost`.
    pub stage: String,
    /// Reason of the move; stored in the event meta.
    pub note: Option<String>,
    /// Mandatory when the target stage is `lost`.
    pub lost_reason: Option<String>,
    /// New probability, 0–100.
    pub probability: Option<i32>,
    /// New amount as a decimal string.
    pub value: Option<String>,
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

#[tool_router(router = write_tool_router, vis = "pub")]
impl CrmServer {
    #[tool(description = "Create a company and return its card.")]
    pub async fn crm_create_company(
        &self,
        Parameters(args): Parameters<CreateCompanyArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match create_company(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Patch a company. Only the fields inside `patch` change.")]
    pub async fn crm_update_company(
        &self,
        Parameters(args): Parameters<UpdateCompanyArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match update_company(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Create a contact and return its card.")]
    pub async fn crm_create_contact(
        &self,
        Parameters(args): Parameters<CreateContactArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match create_contact(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Patch a contact. Only the fields inside `patch` change.")]
    pub async fn crm_update_contact(
        &self,
        Parameters(args): Parameters<UpdateContactArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match update_contact(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Log an interaction that already happened.")]
    pub async fn crm_log_interaction(
        &self,
        Parameters(args): Parameters<LogInteractionArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match log_interaction(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Schedule a pending task with a due date.")]
    pub async fn crm_schedule_task(
        &self,
        Parameters(args): Parameters<ScheduleTaskArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match schedule_task(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Complete a task, optionally chaining a follow-up task.")]
    pub async fn crm_complete_task(
        &self,
        Parameters(args): Parameters<CompleteTaskArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match complete_task(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Move a task to a new due date.")]
    pub async fn crm_reschedule_task(
        &self,
        Parameters(args): Parameters<RescheduleTaskArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match reschedule_task(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Create a deal on a company and business line.")]
    pub async fn crm_create_deal(
        &self,
        Parameters(args): Parameters<CreateDealArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match create_deal(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }

    #[tool(description = "Move a deal to another stage; `won` and `lost` close it.")]
    pub async fn crm_move_deal(
        &self,
        Parameters(args): Parameters<MoveDealArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let ctx = McpContext::from_request(&context)?;
        if let Err(denied) = require(&ctx, Scope::Write) {
            return Ok(denied);
        }
        Ok(match move_deal(&ctx, args).await {
            Ok(value) => ok(value),
            Err(error) => fail(error),
        })
    }
}

// ---------------------------------------------------------------------------
// Implementations
// ---------------------------------------------------------------------------

/// Attribution envelope: which credential wrote, and which agent owns it.
fn actor(ctx: &McpContext) -> Value {
    json!({
        "kind": ActorKind::ApiKey.as_str(),
        "actor_id": ctx.auth.key_id,
        "key_id": ctx.auth.key_id,
        "agent_user_id": ctx.auth.user_id,
    })
}

async fn create_company(ctx: &McpContext, args: CreateCompanyArgs) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let business_line_ids = match args.business_lines.as_deref() {
        Some(references) => {
            let mut ids = Vec::with_capacity(references.len());
            for reference in references {
                ids.push(resolve_business_line(db, reference).await?);
            }
            Some(ids)
        }
        None => None,
    };
    let primary_business_line_id = business_line_ids
        .as_ref()
        .and_then(|ids| ids.first().cloned());

    let company = CompanyService::from_db(db)
        .create(
            CreateCompany {
                name: args.name,
                legal_name: args.legal_name,
                domain: args.domain,
                website: args.website,
                industry: args.industry,
                size: args.size,
                country: args.country,
                city: args.city,
                address: args.address,
                postal_code: args.postal_code,
                phone: args.phone,
                relationship: parse_enum("relationship", args.relationship.as_deref())?,
                business_line_ids,
                primary_business_line_id,
                owner_id: args.owner_id,
                source: args.source,
                tags: args.tags,
                notes: args.notes,
                external_ids: None,
            },
            &ctx.auth.key_id,
        )
        .await?;

    Ok(json!({
        "created": crate::domain::companies::CompanySummary::from_company(&company),
        "actor": actor(ctx),
    }))
}

async fn update_company(ctx: &McpContext, args: UpdateCompanyArgs) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let patch = args.patch;
    let business_line_ids = match patch.business_lines.as_deref() {
        Some(references) => {
            let mut ids = Vec::with_capacity(references.len());
            for reference in references {
                ids.push(resolve_business_line(db, reference).await?);
            }
            Some(ids)
        }
        None => None,
    };
    let primary_business_line_id = business_line_ids
        .as_ref()
        .and_then(|ids| ids.first().cloned());

    let company = CompanyService::from_db(db)
        .update(
            &args.company_id,
            UpdateCompany {
                name: patch.name,
                legal_name: patch.legal_name.map(Some),
                domain: patch.domain.map(Some),
                website: patch.website.map(Some),
                industry: patch.industry.map(Some),
                size: patch.size.map(Some),
                country: patch.country.map(Some),
                city: patch.city.map(Some),
                address: patch.address.map(Some),
                postal_code: patch.postal_code.map(Some),
                phone: patch.phone.map(Some),
                relationship: parse_enum("relationship", patch.relationship.as_deref())?,
                business_line_ids,
                primary_business_line_id: primary_business_line_id.map(Some),
                owner_id: patch.owner_id.map(Some),
                source: patch.source.map(Some),
                tags: patch.tags,
                notes: patch.notes.map(Some),
                external_ids: None,
            },
            &ctx.auth.key_id,
        )
        .await?;

    Ok(json!({
        "updated": crate::domain::companies::CompanySummary::from_company(&company),
        "actor": actor(ctx),
    }))
}

async fn create_contact(ctx: &McpContext, args: CreateContactArgs) -> Result<Value, AppError> {
    let contact = ContactService::from_db(&ctx.state.db)
        .create(
            CreateContact {
                first_name: args.first_name,
                last_name: args.last_name,
                email: args.email,
                emails_secondary: None,
                phone: args.phone,
                mobile: args.mobile,
                job_title: args.job_title,
                company_id: args.company_id,
                role_in_company: parse_enum("role_in_company", args.role_in_company.as_deref())?,
                is_primary: args.is_primary,
                linkedin: args.linkedin,
                locale: args.locale,
                status: parse_enum("status", args.status.as_deref())?,
                consent: None,
                tags: args.tags,
                notes: args.notes,
                source: args.source,
                external_ids: None,
                owner_id: None,
            },
            &ctx.auth.key_id,
        )
        .await?;

    Ok(json!({
        "created": crate::domain::contacts::ContactSummary::from_contact(&contact),
        "actor": actor(ctx),
    }))
}

async fn update_contact(ctx: &McpContext, args: UpdateContactArgs) -> Result<Value, AppError> {
    let patch = args.patch;
    let contact = ContactService::from_db(&ctx.state.db)
        .update(
            &args.contact_id,
            UpdateContact {
                first_name: patch.first_name,
                last_name: patch.last_name,
                email: patch.email.map(Some),
                emails_secondary: None,
                phone: patch.phone.map(Some),
                mobile: patch.mobile.map(Some),
                job_title: patch.job_title.map(Some),
                company_id: patch.company_id.map(Some),
                role_in_company: parse_enum("role_in_company", patch.role_in_company.as_deref())?
                    .map(Some),
                is_primary: patch.is_primary,
                linkedin: patch.linkedin.map(Some),
                locale: patch.locale.map(Some),
                status: parse_enum("status", patch.status.as_deref())?,
                consent: None,
                tags: patch.tags,
                notes: patch.notes.map(Some),
                source: None,
                external_ids: None,
                owner_id: None,
            },
            &ctx.auth.key_id,
        )
        .await?;

    Ok(json!({
        "updated": crate::domain::contacts::ContactSummary::from_contact(&contact),
        "actor": actor(ctx),
    }))
}

async fn log_interaction(ctx: &McpContext, args: LogInteractionArgs) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let business_line_id = match args.business_line.as_deref().map(str::trim) {
        Some(reference) if !reference.is_empty() => {
            Some(resolve_business_line(db, reference).await?)
        }
        _ => None,
    };
    let warning = guard_contacts(ctx, args.contact_ids.as_deref()).await?;
    let occurred_at = args
        .occurred_at
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));

    let activity = ActivityService::from_db(db)
        .create(
            CreateActivity {
                kind: Kind::Interaction,
                activity_type: parse_enum::<ActivityType>(
                    "activity_type",
                    Some(args.activity_type.as_str()),
                )?
                .unwrap_or(ActivityType::Other),
                title: args.title,
                summary: args.summary,
                outcome: parse_enum("outcome", args.outcome.as_deref())?,
                occurred_at: Some(occurred_at),
                due_at: None,
                status: None,
                priority: None,
                company_id: args.company_id,
                contact_ids: args.contact_ids,
                deal_id: args.deal_id,
                business_line_id,
                owner_id: args.owner_id,
                duration_min: args.duration_min,
                links: None,
                remind_at: None,
                completion_outcome: None,
                cancellation_reason: None,
                external_ids: None,
            },
            &ctx.auth.key_id,
            ActorKind::ApiKey,
        )
        .await?;

    Ok(json!({
        "created": activity,
        "actor": actor(ctx),
        "warning": warning,
    }))
}

async fn schedule_task(ctx: &McpContext, args: ScheduleTaskArgs) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let business_line_id = match args.business_line.as_deref().map(str::trim) {
        Some(reference) if !reference.is_empty() => {
            Some(resolve_business_line(db, reference).await?)
        }
        _ => None,
    };
    let warning = guard_contacts(ctx, args.contact_ids.as_deref()).await?;
    let activity_type = match args.activity_type.as_deref() {
        Some(raw) => {
            parse_enum::<ActivityType>("activity_type", Some(raw))?.unwrap_or(ActivityType::Other)
        }
        None => ActivityType::Other,
    };

    let activity = ActivityService::from_db(db)
        .create(
            CreateActivity {
                kind: Kind::Task,
                activity_type,
                title: args.title,
                summary: args.summary,
                outcome: None,
                occurred_at: None,
                due_at: Some(args.due_at),
                status: None,
                priority: parse_enum("priority", args.priority.as_deref())?,
                company_id: args.company_id,
                contact_ids: args.contact_ids,
                deal_id: args.deal_id,
                business_line_id,
                owner_id: args.owner_id,
                duration_min: None,
                links: None,
                remind_at: args.remind_at,
                completion_outcome: None,
                cancellation_reason: None,
                external_ids: None,
            },
            &ctx.auth.key_id,
            ActorKind::ApiKey,
        )
        .await?;

    Ok(json!({
        "created": activity,
        "actor": actor(ctx),
        "warning": warning,
    }))
}

async fn complete_task(ctx: &McpContext, args: CompleteTaskArgs) -> Result<Value, AppError> {
    let next_action = match args.next_action {
        Some(next) => Some(NextAction {
            title: next.title,
            activity_type: parse_enum::<ActivityType>(
                "activity_type",
                Some(next.activity_type.as_str()),
            )?
            .unwrap_or(ActivityType::Other),
            due_at: next.due_at,
            summary: next.summary,
            priority: parse_enum("priority", next.priority.as_deref())?,
            owner_id: next.owner_id,
            remind_at: next.remind_at,
        }),
        None => None,
    };

    let activity = ActivityService::from_db(&ctx.state.db)
        .complete(
            &args.task_id,
            CompleteActivity {
                outcome: args.completion_outcome,
                next_action,
            },
            &ctx.auth.key_id,
            ActorKind::ApiKey,
        )
        .await?;

    Ok(json!({
        "updated": activity,
        "actor": actor(ctx),
    }))
}

async fn reschedule_task(ctx: &McpContext, args: RescheduleTaskArgs) -> Result<Value, AppError> {
    let activity = ActivityService::from_db(&ctx.state.db)
        .reschedule(
            &args.task_id,
            RescheduleActivity {
                due_at: args.due_at,
                reason: args.reason,
            },
            &ctx.auth.key_id,
            ActorKind::ApiKey,
        )
        .await?;

    Ok(json!({
        "updated": activity,
        "actor": actor(ctx),
    }))
}

async fn create_deal(ctx: &McpContext, args: CreateDealArgs) -> Result<Value, AppError> {
    let db = &ctx.state.db;
    let business_line_id = resolve_business_line(db, &args.business_line).await?;

    let deal = DealService::from_db(db)
        .create(
            CreateDeal {
                title: args.title,
                company_id: args.company_id,
                business_line_id,
                stage: parse_enum("stage", args.stage.as_deref())?,
                value: args.value,
                currency: args.currency,
                probability: args.probability,
                expected_close_date: args.expected_close_date,
                owner_id: args.owner_id,
                primary_contact_id: args.primary_contact_id,
                source: args.source,
                lost_reason: args.lost_reason,
                notes: None,
            },
            &ctx.auth.key_id,
            ActorKind::ApiKey,
        )
        .await?;

    Ok(json!({
        "created": deal,
        "actor": actor(ctx),
    }))
}

async fn move_deal(ctx: &McpContext, args: MoveDealArgs) -> Result<Value, AppError> {
    let stage: Stage = parse_enum("stage", Some(args.stage.as_str()))?.ok_or_else(|| {
        AppError::new(
            "validation_failed",
            StatusCode::BAD_REQUEST,
            "stage es obligatoria",
        )
    })?;

    let deal = DealService::from_db(&ctx.state.db)
        .update(
            &args.deal_id,
            UpdateDeal {
                title: None,
                company_id: None,
                business_line_id: None,
                stage: Some(stage),
                currency: None,
                probability: args.probability,
                note: args.note,
                value: args.value.map(Some),
                expected_close_date: None,
                owner_id: None,
                primary_contact_id: None,
                source: None,
                lost_reason: args.lost_reason.map(Some),
                notes: None,
            },
            &ctx.auth.key_id,
            ActorKind::ApiKey,
        )
        .await?;

    Ok(json!({
        "updated": deal,
        "actor": actor(ctx),
    }))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `do_not_contact` guard (docs/MCP.md §7).
///
/// If **every** referenced contact is `do_not_contact` the write is refused
/// with `403 do_not_contact`; with a mix the write happens and the answer
/// carries a warning naming how many contacts were skipped by a human.
async fn guard_contacts(
    ctx: &McpContext,
    contact_ids: Option<&[String]>,
) -> Result<Option<String>, AppError> {
    let Some(contact_ids) = contact_ids.filter(|ids| !ids.is_empty()) else {
        return Ok(None);
    };
    let service = ContactService::from_db(&ctx.state.db);
    let mut blocked = 0usize;
    for id in contact_ids {
        let contact = service.get(id).await?;
        if contact.status == ContactStatus::DoNotContact {
            blocked += 1;
        }
    }
    let total = contact_ids.len();
    if blocked == total {
        return Err(AppError::new(
            "do_not_contact",
            StatusCode::FORBIDDEN,
            format!(
                "los {total} contactos están en do_not_contact: no se puede crear una acción nueva \
                 sobre ellos"
            ),
        ));
    }
    if blocked > 0 {
        return Ok(Some(format!(
            "{blocked} de {total} contactos están en do_not_contact"
        )));
    }
    Ok(None)
}

/// Parses an enum the API way: `snake_case` in, typed value out.
///
/// The error message repeats the rejected value, so an agent can retry without
/// reading the docs.
fn parse_enum<T>(field: &str, raw: Option<&str>) -> Result<Option<T>, AppError>
where
    T: serde::de::DeserializeOwned + std::fmt::Debug,
{
    let Some(raw) = raw else { return Ok(None) };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    serde_json::from_value::<T>(Value::String(trimmed.to_owned()))
        .map(Some)
        .map_err(|_| {
            AppError::new(
                "validation_failed",
                StatusCode::BAD_REQUEST,
                format!("{field} inválido: «{trimmed}»"),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::activities::Priority;

    #[test]
    fn enum_parsing_reports_the_field_and_the_value() {
        let error = parse_enum::<ActivityType>("activity_type", Some("telepatía"))
            .expect_err("unknown activity type must fail");
        assert_eq!(error.code, "validation_failed");
        assert!(error.message.contains("activity_type"));
        assert!(error.message.contains("telepatía"));
    }

    #[test]
    fn enum_parsing_accepts_empty_and_missing_values() {
        assert!(parse_enum::<Priority>("priority", None).is_ok());
        assert!(parse_enum::<Priority>("priority", Some("  ")).is_ok());
        let parsed = parse_enum::<Priority>("priority", Some("high")).expect("valid priority");
        assert!(parsed.is_some());
    }

    #[test]
    fn contact_status_parses_from_its_canonical_name() {
        let parsed =
            parse_enum::<ContactStatus>("status", Some("do_not_contact")).expect("valid status");
        assert!(parsed.is_some());
    }

    #[test]
    fn actor_kind_exposes_the_api_key_value() {
        assert_eq!(ActorKind::ApiKey.as_str(), "api_key");
    }
}
