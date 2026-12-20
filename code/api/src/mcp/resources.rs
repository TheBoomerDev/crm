//! MCP resources (docs/MCP.md §4): read-only Markdown cards.
//!
//! A resource is what an agent *reads* to get context, so the format is
//! Markdown with the facts a human would read aloud, not a JSON dump. The data
//! comes from the same services as the tools, so a card can never disagree with
//! `crm_get_company`.

use rmcp::model::{ListResourceTemplatesResult, ListResourcesResult, Resource, ResourceTemplate};

use axum::http::StatusCode;

use crate::domain::activities::{ActivityFilters, ActivityService, CalendarService};
use crate::domain::companies::CompanyService;
use crate::domain::contacts::ContactService;
use crate::domain::deals::{DealFilters, DealService, PipelineFilters, PipelineService};
use crate::error::AppError;

use super::context::McpContext;

/// URI of the pipeline resource.
pub const PIPELINE_URI: &str = "crm://pipeline";

/// Template of a company card.
pub const COMPANY_TEMPLATE: &str = "crm://company/{company_id}";

/// Template of a contact card.
pub const CONTACT_TEMPLATE: &str = "crm://contact/{contact_id}";

/// Template of a one-day agenda.
pub const AGENDA_TEMPLATE: &str = "crm://agenda/{date}";

/// Concrete resources: the pipeline is the only one without parameters.
pub fn list() -> ListResourcesResult {
    ListResourcesResult::with_all_items(vec![
        Resource::new(PIPELINE_URI, "pipeline")
            .with_title("Estado del pipeline")
            .with_description("Columnas del pipeline con conteo y valor por etapa")
            .with_mime_type("text/markdown"),
    ])
}

/// Parameterized resources.
pub fn templates() -> ListResourceTemplatesResult {
    ListResourceTemplatesResult::with_all_items(vec![
        ResourceTemplate::new(COMPANY_TEMPLATE, "company")
            .with_title("Ficha de empresa")
            .with_description("Empresa, contactos, oportunidades y próxima acción")
            .with_mime_type("text/markdown"),
        ResourceTemplate::new(CONTACT_TEMPLATE, "contact")
            .with_title("Ficha de contacto")
            .with_description("Contacto, empresa y últimas actividades")
            .with_mime_type("text/markdown"),
        ResourceTemplate::new(AGENDA_TEMPLATE, "agenda")
            .with_title("Agenda de un día")
            .with_description("Actividades de una fecha, `YYYY-MM-DD`")
            .with_mime_type("text/markdown"),
    ])
}

/// Reads a resource by URI and returns its Markdown body.
pub async fn read(ctx: &McpContext, uri: &str) -> Result<String, AppError> {
    let db = &ctx.state.db;

    if uri == PIPELINE_URI {
        return pipeline_markdown(db).await;
    }
    if let Some(id) = uri.strip_prefix("crm://company/") {
        return company_markdown(db, id).await;
    }
    if let Some(id) = uri.strip_prefix("crm://contact/") {
        return contact_markdown(db, id).await;
    }
    if let Some(date) = uri.strip_prefix("crm://agenda/") {
        return agenda_markdown(db, date).await;
    }

    Err(AppError::not_found(format!(
        "recurso MCP desconocido: {uri}"
    )))
}

async fn company_markdown(db: &mongodb::Database, company_id: &str) -> Result<String, AppError> {
    let company = CompanyService::from_db(db).get(company_id).await?;
    let contacts = ContactService::from_db(db)
        .list_by_company(&company.id, None, 20)
        .await?;
    let deals = DealService::from_db(db)
        .list_with_filters(DealFilters {
            company_id: Some(company.id.clone()),
            limit: Some(10),
            ..DealFilters::default()
        })
        .await?;
    let activities = ActivityService::from_db(db)
        .list_with_filters(ActivityFilters {
            company_id: Some(company.id.clone()),
            limit: Some(10),
            ..ActivityFilters::default()
        })
        .await?;
    let next_action = CalendarService::from_db(db)
        .next_actions(1, 90, true, None, Some(&company.id))
        .await?
        .into_iter()
        .next();

    let mut out = format!("# {}\n\n", company.name);
    if let Some(legal_name) = company.legal_name.as_deref() {
        out.push_str(&format!("- Razón social: {legal_name}\n"));
    }
    if let Some(domain) = company.domain.as_deref() {
        out.push_str(&format!("- Dominio: {domain}\n"));
    }
    if let Some(industry) = company.industry.as_deref() {
        out.push_str(&format!("- Sector: {industry}\n"));
    }
    out.push_str(&format!("- Relación: {}\n", company.relationship.as_str()));
    if let Some(city) = company.city.as_deref() {
        out.push_str(&format!("- Ciudad: {city}\n"));
    }
    if let Some(country) = company.country.as_deref() {
        out.push_str(&format!("- País: {country}\n"));
    }

    out.push_str("\n## Contactos\n\n");
    if contacts.is_empty() {
        out.push_str("_Sin contactos._\n");
    } else {
        for contact in contacts {
            out.push_str(&format!(
                "- {} — {}{}\n",
                contact.full_name,
                contact.email.as_deref().unwrap_or("sin email"),
                contact
                    .job_title
                    .as_deref()
                    .map(|title| format!(" ({title})"))
                    .unwrap_or_default()
            ));
        }
    }

    out.push_str("\n## Oportunidades\n\n");
    if deals.items.is_empty() {
        out.push_str("_Sin oportunidades._\n");
    } else {
        for deal in &deals.items {
            out.push_str(&format!(
                "- {} — {} · {}\n",
                deal.title,
                deal.stage.as_str(),
                deal.value
                    .as_ref()
                    .map(|value| format!("{value} {}", deal.currency))
                    .unwrap_or_default()
            ));
        }
    }

    out.push_str("\n## Próxima acción\n\n");
    match next_action {
        Some(item) => {
            out.push_str(&format!(
                "- {} ({}), vence {}\n",
                item.activity.title,
                item.activity.activity_type.as_str(),
                item.activity.due_at.as_deref().unwrap_or("sin fecha")
            ));
        }
        None => out.push_str("_No hay ninguna acción pendiente._\n"),
    }

    out.push_str("\n## Últimas actividades\n\n");
    if activities.items.is_empty() {
        out.push_str("_Sin actividades registradas._\n");
    } else {
        for activity in &activities.items {
            out.push_str(&format!(
                "- {} ({}) — {}\n",
                activity.title,
                activity.activity_type.as_str(),
                activity
                    .occurred_at
                    .as_deref()
                    .or(activity.due_at.as_deref())
                    .unwrap_or("sin fecha")
            ));
        }
    }

    Ok(out)
}

async fn contact_markdown(db: &mongodb::Database, contact_id: &str) -> Result<String, AppError> {
    let contact = ContactService::from_db(db).get(contact_id).await?;
    let company = match contact.company_id.as_deref() {
        Some(id) => Some(CompanyService::from_db(db).get(id).await?),
        None => None,
    };
    let activities = ActivityService::from_db(db)
        .list_with_filters(ActivityFilters {
            contact_id: Some(contact.id.clone()),
            limit: Some(10),
            ..ActivityFilters::default()
        })
        .await?;

    let mut out = format!("# {}\n\n", contact.full_name);
    if let Some(email) = contact.email.as_deref() {
        out.push_str(&format!("- Email: {email}\n"));
    }
    if let Some(phone) = contact.phone.as_deref() {
        out.push_str(&format!("- Teléfono: {phone}\n"));
    }
    if let Some(job_title) = contact.job_title.as_deref() {
        out.push_str(&format!("- Cargo: {job_title}\n"));
    }
    out.push_str(&format!("- Estado: {}\n", contact.status.as_str()));
    if let Some(company) = company.as_ref() {
        out.push_str(&format!("- Empresa: {}\n", company.name));
    }

    out.push_str("\n## Últimas actividades\n\n");
    if activities.items.is_empty() {
        out.push_str("_Sin actividades registradas._\n");
    } else {
        for activity in &activities.items {
            out.push_str(&format!(
                "- {} ({})\n",
                activity.title,
                activity.activity_type.as_str()
            ));
        }
    }

    Ok(out)
}

async fn agenda_markdown(db: &mongodb::Database, date: &str) -> Result<String, AppError> {
    let day = chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").map_err(|_| {
        AppError::new(
            "validation_failed",
            StatusCode::BAD_REQUEST,
            format!("la fecha del recurso debe ser YYYY-MM-DD (llegó «{date}»)"),
        )
    })?;
    let calendar = CalendarService::from_db(db)
        .range_with(day, day, false)
        .await?;

    let mut out = format!("# Agenda del {date}\n\n");
    let items = calendar.days.get(date).map(Vec::as_slice).unwrap_or(&[]);
    if items.is_empty() {
        out.push_str("_No hay nada agendado._\n");
        return Ok(out);
    }
    for item in items {
        out.push_str(&format!(
            "- {} — {} · {} · {}{}\n",
            item.at,
            item.title,
            item.activity_type.as_str(),
            item.priority.as_str(),
            item.company
                .as_ref()
                .map(|company| format!(" · {}", company.name))
                .unwrap_or_default()
        ));
    }
    Ok(out)
}

async fn pipeline_markdown(db: &mongodb::Database) -> Result<String, AppError> {
    let pipeline = PipelineService::from_db(db)
        .build(PipelineFilters::default())
        .await?;
    let mut out = String::from("# Pipeline\n\n");
    if pipeline.columns.is_empty() {
        out.push_str("_No hay oportunidades._\n");
        return Ok(out);
    }
    for column in &pipeline.columns {
        out.push_str(&format!(
            "## {} ({})\n\n",
            column.stage.as_str(),
            column.count
        ));
        if column.items.is_empty() {
            out.push_str("_Vacío._\n\n");
            continue;
        }
        for item in &column.items {
            out.push_str(&format!(
                "- {} · {}{}\n",
                item.deal.title,
                item.deal
                    .value
                    .as_deref()
                    .map(|value| format!("{value} "))
                    .unwrap_or_default(),
                item.deal.currency
            ));
        }
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_lists_the_pipeline_and_three_templates() {
        let listed = list();
        assert_eq!(listed.resources.len(), 1);
        assert_eq!(listed.resources[0].uri, PIPELINE_URI);

        let templates = templates();
        assert_eq!(templates.resource_templates.len(), 3);
        assert!(
            templates
                .resource_templates
                .iter()
                .any(|template| template.uri_template == COMPANY_TEMPLATE)
        );
    }
}
