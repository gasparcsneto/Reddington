# Validação de execução na Fase 0

Os testes nesta página executaram código dos snapshots em /tmp. Nenhum teste ou implementação dos projetos de referência foi incorporado ao repositório Reddington. Os resultados se aplicam aos casos executados, não à configuração de produção.

| Evidência | Revisão | Contexto | Resultado |
|---|---|---|---|
| RV-N1 | `e0804bab8702a0a0313b632e4180f3a3cfff4226` | Node 24.22.3, pnpm 12.4.2, Vitest 5.0.1, dependências do lockfile, instalação sem scripts. Dois arquivos de teste; workflow executado nos projetos legacy, VM e QuickJS. | 406 passaram em 2,97 s. Inclui parâmetros, expressões e consultas do grafo. |
| RV-N2 | `e0804bab8702a0a0313b632e4180f3a3cfff4226` | Mesmo Node/pnpm/Vitest, pacote core com dependências locais compiladas. | 131 passaram em 2,93 s. Recorte de grafo, dados afetados, nós desativados, ciclos e reconstrução da pilha em execução parcial. |
| RV-H1 | `0d1146454c1f98757ec420f14ab480c29dc8367e` | CPython 3.14.10, wheels do lockfile, pytest 9.0.2, pytest-asyncio 1.3.0, configuração local sintética. | 124 passaram, 1 ignorado, em 20,97 s. Busca por perfil, claims de subagentes, objetivos e Kanban. |
| RV-H2 | `0d1146454c1f98757ec420f14ab480c29dc8367e` | Mesmo runtime Python, fixture HTTP com LLM simulado em localhost, sem credenciais. | 326 passaram em 57,50 s. Compressão, solicitação de aprovação e fallback de configuração de checkpoints. |

A primeira tentativa Hermes em Python 3.12 sem pytest motivou a preparação isolada. Com Python 3.14 e as ferramentas de teste instaladas, a suíte inicialmente precisou das dependências fixadas. Na expansão RV-H2, o sandbox padrão bloqueou socket loopback, com 170 casos aprovados e 156 erros de setup. O resultado final RV-H2 é da repetição autorizada com ambiente limpo e o fixture local disponível.

A versão n8n 3.5.6 não retornou artefato no endpoint npm `n8n/3.5.6` consultado, então foram usados o snapshot e os pacotes do lockfile. O wrapper JavaScript do pnpm não baixou o binário por seu cliente; a distribuição nativa foi obtida pelo endpoint HTTPS do registro. O build de dependências de `n8n-workflow` executou 14 tarefas com sucesso em 5,211 s. Um aviso de Vite apontou ESM no config carregado como CommonJS. Os testes completaram normalmente.

## Reprodução

Nos snapshots [fixados](sources.md), use as versões de runtime acima. Mantenha um diretório e ambiente de credenciais isolados. Para n8n workflow, instale o subconjunto fixado sem scripts e compile dependências locais.

```sh
pnpm --filter 'n8n-workflow...' install --frozen-lockfile --ignore-scripts
node_modules/.bin/turbo run build:unchecked --filter='n8n-workflow^...' --concurrency=2
cd packages/workflow
node_modules/.bin/vitest run test/workflow.test.ts test/expressions/expression-helpers.test.ts --maxWorkers=2
```

Para RV-N2, execute da raiz do snapshot n8n.

```sh
pnpm --filter 'n8n-core...' install --frozen-lockfile --ignore-scripts
node_modules/.bin/turbo run build:unchecked --filter='n8n-core^...' --concurrency=2
cd packages/core
node_modules/.bin/vitest run src/execution-engine/partial-execution-utils/__tests__ --maxWorkers=2
```

Para Hermes, use venv em diretório temporário. Instale pytest 9.0.2 e pytest-asyncio 1.3.0 em wheels junto ao conjunto do lockfile oficial. Configure `HERMES_HOME` como diretório descartável. RV-H2 precisa permitir socket no loopback para o fixture.

```sh
uv sync --locked --no-dev --no-install-project --no-build --inexact
python -m pytest -q tests/tools/test_session_search_profile_scope.py tests/tools/test_delegate_resumable_claims.py tests/hermes_cli/test_goals.py tests/hermes_cli/test_kanban_db.py
python -m pytest -q -rs --tb=line tests/agent/test_context_compressor.py tests/tools/test_request_tool_approval.py tests/tui_gateway/test_checkpoints_config_fallback.py
```

Os resultados dependem da suíte e do ambiente. Seguem pendentes a instalação completa do serviço n8n com UI, webhooks, Redis e licença de edição quando necessária, e ensaios integrados de gateway, sandbox e recuperação externa no Hermes.
