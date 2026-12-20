# crm — atajos de desarrollo local.
#
# Todos los targets que ejecutan node/npm/vite pasan por `scripts/env.sh`,
# que sanea el PATH: en este host `node` apunta a un shim de proto y los
# scripts de npm fallan con `proto::commands::run::fallback_loop`
# ("recursive execution loop"). Ver el comentario de scripts/env.sh.
#
#   make dev     mongo + api + web (deps primero)
#   make down    para los contenedores; NUNCA borra el volumen
#   make reset   pide confirmación y borra el volumen crm_mongo_data

SHELL := /bin/bash

# Ruta absoluta: los targets hacen `cd code/app` y las relativas se rompen.
ENV_SH := bash $(CURDIR)/scripts/env.sh
.DEFAULT_GOAL := help

MONGO_VOLUME := crm_mongo_data
COMPOSE      := docker compose

.PHONY: help dev deps api web mongo demo test lint fmt build down reset i18n gate e2e verify

help: ## lista los targets disponibles
	@grep -hE '^[a-z0-9]+:.*## ' $(MAKEFILE_LIST) | sed -E 's/:.*## /	/'

dev: deps mongo ## mongo + api + web en un solo comando
	@bash scripts/dev.sh

demo: mongo ## datos de demostración (10 empresas, 25 contactos) sobre mongo
	@bash -c 'set -euo pipefail; source scripts/env.sh; \
		if [ -f .env ]; then set -a; . ./.env; set +a; fi; \
		cd code/api && cargo run --quiet -- seed-demo'

deps: ## instala dependencias de front y back (npm install + cargo fetch)
	@echo "→ deps: npm install (code/app)"
	@cd code/app && $(ENV_SH) npm install --no-audit --no-fund
	@echo "→ deps: cargo fetch (code/api)"
	@cd code/api && cargo fetch

api: ## API Rust en 127.0.0.1:8090 (carga el .env de la raíz)
	@bash -c 'set -euo pipefail; source scripts/env.sh; \
		if [ -f .env ]; then set -a; . ./.env; set +a; fi; \
		cd code/api && exec cargo run'

web: ## Vite dev server en localhost:5173
	@cd code/app && $(ENV_SH) npm run dev

mongo: ## levanta mongo:7 en 127.0.0.1:27027 y espera a que esté sano
	@$(COMPOSE) up -d --wait mongo
	@$(COMPOSE) ps

test: ## tests de la API + typecheck del front
	@cd code/api && cargo test
	@cd code/app && $(ENV_SH) npm run typecheck

i18n: ## paridad de claves EN/ES y literales JSX sin traducir
	@/usr/bin/node scripts/i18n_check.mjs

lint: ## clippy (deny warnings) + tsc --noEmit
	@cd code/api && cargo clippy --all-targets -- -D warnings
	@cd code/app && $(ENV_SH) npm run typecheck

fmt: ## formatea el código Rust
	@cd code/api && cargo fmt --all
	@echo "nota: el front todavía no tiene formateador configurado (prettier pendiente)."

build: ## build de la API (debug) + build de producción del front
	@cd code/api && cargo build
	@cd code/app && $(ENV_SH) npm run build

e2e: ## Playwright contra el build de producción (chromium)
	@cd code/app && $(ENV_SH) npx playwright test

verify: ## arranque real: mongo + seed admin + login + sesión + smoke
	@bash scripts/verify-start.sh

gate: ## TODO antes de commitear: fmt, clippy, tests, typecheck, i18n, e2e
	@echo "→ fmt"
	@cd code/api && cargo fmt --check
	@echo "→ clippy"
	@cd code/api && cargo clippy --all-targets -- -D warnings
	@echo "→ tests api"
	@cd code/api && cargo test
	@echo "→ typecheck + tests web"
	@cd code/app && $(ENV_SH) npm run typecheck && $(ENV_SH) npm run test
	@echo "→ i18n"
	@/usr/bin/node scripts/i18n_check.mjs
	@echo "→ e2e"
	@cd code/app && $(ENV_SH) npx playwright test
	@echo "→ contenedores de test"
	@test -z "$$(docker ps -a --format '{{.Names}}' | grep -E 'crm-test-' || true)" \
		|| (echo "quedan contenedores de test: revisa docker ps -a" && exit 1)
	@echo "GATE OK"

down: ## para los contenedores; conserva el volumen y los datos
	@$(COMPOSE) down
	@echo "volumen $(MONGO_VOLUME) intacto (usa 'make reset' para borrarlo)."

reset: ## BORRA el volumen crm_mongo_data (pide confirmación explícita)
	@printf '\n  make reset elimina el contenedor de Mongo y el volumen "%s".\n  Se pierden empresas, contactos, actividades y usuarios locales.\n\n' "$(MONGO_VOLUME)"
	@read -r -p "  Escribe 'borrar' para confirmar: " answer; \
		if [ "$$answer" != "borrar" ]; then echo "  reset cancelado."; exit 1; fi
	@$(COMPOSE) down
	@docker volume rm $(MONGO_VOLUME)
	@echo "volumen $(MONGO_VOLUME) eliminado."
