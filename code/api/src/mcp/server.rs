//! The MCP server: one handler that owns the tool router and the resources.
//!
//! The handler is cheap to clone: [`AppState`] is a handle (connection pool plus
//! config) and the tool router is a static catalogue. rmcp builds one handler
//! per MCP session, so cloning has to be free of I/O.

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, tool_handler};

use crate::state::AppState;

use super::resources;

/// Instructions the client receives in `initialize`.
///
/// They are the one place where an agent learns the rules that the tool
/// descriptions cannot carry: read by default, write needs a scope, and there
/// is no delete.
const INSTRUCTIONS: &str = "\
CRM de la agencia: empresas, contactos, actividades, tareas y oportunidades.

- Lectura por defecto. Las tools que escriben necesitan el scope `write` en la \
API key; sin él devuelven `insufficient_scope`.
- No existe ninguna tool de borrado ni de archivo: si algo sobra, se cancela o \
se anota, y el borrado lo hace una persona en la UI.
- Los importes van como texto decimal (`\"14500.00\"`), nunca como número JSON.
- Las fechas son ISO-8601; los días, `YYYY-MM-DD`.
- Los errores llegan como `{ \"error\": { \"code\", \"status\", \"message\" } }`.";

/// MCP handler of the CRM.
#[derive(Clone)]
pub struct CrmServer {
    /// Shared state: database handle, config and timezone.
    pub state: AppState,
    /// Catalogue of the 20 tools (10 read, 10 write).
    pub tool_router: ToolRouter<CrmServer>,
}

impl CrmServer {
    /// Builds the handler over `state`.
    pub fn new(state: AppState) -> Self {
        let tool_router = ToolRouter::<CrmServer>::new()
            + CrmServer::read_tool_router()
            + CrmServer::write_tool_router();
        Self { state, tool_router }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for CrmServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new("crm", env!("CARGO_PKG_VERSION")))
        .with_instructions(INSTRUCTIONS.to_owned())
    }

    async fn list_resources(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListResourcesResult, ErrorData> {
        Ok(resources::list())
    }

    async fn list_resource_templates(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListResourceTemplatesResult, ErrorData> {
        Ok(resources::templates())
    }

    async fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, ErrorData> {
        let ctx = super::context::McpContext::from_request(&context)?;
        super::context::require_scope(&ctx.auth, crate::auth::extractors::Scope::Read)?;

        let text = resources::read(&ctx, &request.uri)
            .await
            .map_err(super::convert::to_error_data)?;
        Ok(rmcp::model::ReadResourceResponse::Complete(
            rmcp::model::ReadResourceResult::new(vec![
                rmcp::model::ResourceContents::text(text, request.uri)
                    .with_mime_type("text/markdown"),
            ]),
        ))
    }
}
