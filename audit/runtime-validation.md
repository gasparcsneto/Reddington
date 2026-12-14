# Validação de execução na Fase 0

Os testes de pacote executaram código dos snapshots em /tmp. O smoke test observou a distribuição oficial separadamente. Nenhum teste ou implementação dos projetos de referência foi incorporado ao repositório Reddington. Os resultados se aplicam aos casos executados, não à configuração de produção.

| Evidência | Revisão | Contexto | Resultado |
|---|---|---|---|
| RV-N1 | `e0804bab8702a0a0313b632e4180f3a3cfff4226` | Node 24.22.3, pnpm 12.4.2, Vitest 5.0.1, dependências do lockfile, instalação sem scripts. Dois arquivos de teste; workflow executado nos projetos legacy, VM e QuickJS. | 406 passaram em 2,97 s. Inclui parâmetros, expressões e consultas do grafo. |
| RV-N2 | `e0804bab8702a0a0313b632e4180f3a3cfff4226` | Mesmo Node/pnpm/Vitest, pacote core com dependências locais compiladas. | 131 passaram em 2,93 s. Recorte de grafo, dados afetados, nós desativados, ciclos e reconstrução da pilha em execução parcial. |
| RV-N3 | `e0804bab8702a0a0313b632e4180f3a3cfff4226` | Mesmo Node/pnpm/Vitest com build adicional de `n8n-nodes-base`. Suites `workflow-execute` e `workflow-execute-run-node`. | 202 passaram em 2,46 s. Inclui execução de workflows e de nós no pacote core. |
| RV-N4 | n8n 3.5.6, imagem linux/amd64 fixada por digest | Contêiner descartável com rede isolada, SQLite padrão, dois workflows autorais. | Workflow com gatilho manual via CLI retornou o número 42. Health check HTTP 200. Webhook publicado retornou HTTP 200 e o número 84. |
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

Para RV-N3, instale e compile também o pacote de nós, que fornece os módulos importados pela suíte.

```sh
pnpm --filter 'n8n-nodes-base...' install --frozen-lockfile --ignore-scripts
node_modules/.bin/turbo run build:unchecked --filter=n8n-nodes-base --concurrency=2
cd packages/core
node_modules/.bin/vitest run src/execution-engine/__tests__/workflow-execute.test.ts src/execution-engine/__tests__/workflow-execute-run-node.test.ts --maxWorkers=2
```

A primeira tentativa de RV-N3 encontrou 48 casos aprovados e uma suíte que não coletou testes devido à importação de `nodes-base/dist/nodes/If/If.node`. O resultado citado na tabela é da repetição após o build de `n8n-nodes-base`, sem somar os 48 casos novamente.

Para Hermes, use venv em diretório temporário. Instale pytest 9.0.2 e pytest-asyncio 1.3.0 em wheels junto ao conjunto do lockfile oficial. Configure `HERMES_HOME` como diretório descartável. RV-H2 precisa permitir socket no loopback para o fixture.

```sh
uv sync --locked --no-dev --no-install-project --no-build --inexact
python -m pytest -q tests/tools/test_session_search_profile_scope.py tests/tools/test_delegate_resumable_claims.py tests/hermes_cli/test_goals.py tests/hermes_cli/test_kanban_db.py
python -m pytest -q -rs --tb=line tests/agent/test_context_compressor.py tests/tools/test_request_tool_approval.py tests/tui_gateway/test_checkpoints_config_fallback.py
```

Os resultados dependem da suíte e do ambiente. Seguem pendentes a verificação de UI, Redis/workers e licença aplicada a edições do n8n, além de gateway, sandbox e recuperação de efeitos externos no Hermes.

## Imagem oficial e fixture autoral

A imagem oficial `docker.n8n.io/n8nio/n8n:3.5.6` foi resolvida para o manifesto linux/amd64 `sha256:e0ecd0ca1c41f61a26187391d562ca73b9e6e92dc3a383b546457c6ba5f7972b`. O label de versão e `n8n --version` identificaram 3.5.6. A imagem consultada não publicou label OCI de commit; os testes de código dos pacotes anteriores estão ligados ao SHA Git e a observação do contêiner a este digest.

O [fixture autoral](n8n/fixtures/smoke-workflows.json), SHA-256 `92aca5e268f3c4b47945d5d68cf5bcfe1cc6070f278fbd83a58e55d4366b3d2c`, tem dois workflows de dois nós e dados sintéticos. Para reproduzir, inicie um contêiner descartável no digest indicado, com rede `none`, sem volumes do host e sem portas publicadas. Copie a fixture para o filesystem do contêiner. Execute `n8n import:workflow --input=<arquivo>` e `n8n execute --id=ReddingtonP0Manual --rawOutput`. Verifique no resultado do nó `Sample output` o valor numérico 42. Depois execute `n8n publish:workflow --id=ReddingtonP0Webhook`, inicie `n8n start` e consulte `/healthz` e `/webhook/reddington-phase0` pelo loopback do contêiner. A resposta esperada é HTTP 200 com valor numérico 84.

Na primeira execução RV-N4, o liveness respondeu antes de o webhook ficar disponível e a chamada imediata retornou 404. Na repetição, a espera pelo registro da rota foi limitada a 20 segundos e a resposta esperada foi observada. O contêiner foi descartado ao terminar. O manifesto da imagem tem aproximadamente 351 MiB de camadas comprimidas. As medições são de validação local, sem benchmark do produto.

A Continuidade 002 complementou a primeira passagem com Canvas, execução por dois workers, interrupção de worker e parada do Redis. Consulte as restrições observadas de recuperação e recursos no [relatório experimental](n8n/continuity-002/README.md).
