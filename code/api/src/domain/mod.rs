//! Dominio: modelos, DTOs y servicios por agregado (companies, contacts, ...).
//!
//! Cada agregado vive en su submodo y se declara aquí. El módulo no conoce HTTP:
//! las rutas traducen su request a los DTOs y llaman al servicio.

pub mod activities;
pub mod api_keys;
pub mod business_lines;
pub mod companies;
pub mod contacts;
pub mod deals;
pub mod imports;
pub mod offers;
pub mod users;
