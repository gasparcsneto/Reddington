# Auditoria integrada do Reddington Studio

**Base da auditoria** — `consolidate/v0.1-editor` em
`d9c6adb6efcf25b19e2dd39dd7b5e5cdf7456f3b`, consultada em 2 de janeiro de 2027.
O objetivo é operar automação visual, conversas e agentes no mesmo produto
com identidade, revisão e estado de execução verificáveis. A análise
combina a matriz de paridade, código, testes, limites de release e os
resultados operacionais do RADES. [Base integrada](https://github.com/gasparcsneto/Reddington/tree/d9c6adb6efcf25b19e2dd39dd7b5e5cdf7456f3b) ·
[Matriz](../PARITY_MATRIX.md) ·
[Encerramento do RADES](https://github.com/gasparcsneto/Reddington/pull/458)

## 1. Cobertura catalogada

| Referência | Total | Completas | Parciais | Ausentes | Fora do plano | Não verificadas |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| n8n | 92 | 26 | 54 | 9 | 3 | 0 |
| Cloudroom | 59 | 7 | 32 | 16 | 4 | 0 |
| Hermes Agent | 90 | 22 | 41 | 24 | 2 | 1 |
| **Total** | **241** | **55** | **127** | **49** | **9** | **1** |

As 55 linhas completas representam 22,82% do catálogo. As linhas têm
tamanhos diferentes. O estado **Completa** expressa a cobertura do recorte
descrito na matriz, incluindo suas restrições de operação. A comparação
com as referências permanece documental.

O [inventário TSV](capability-inventory.tsv) contém as 241 capacidades,
o estado, a linha da matriz, a evidência e a lacuna ou o limite registrado.
Dos 241 registros, 178 citam caminhos literais no campo de evidência.
Todos esses caminhos existem no Git da base. Os outros 63 registros têm
referências de outra forma ou a coluna de evidência vazia. O índice
preserva o vínculo exato por título com as 137 linhas que receberam IDs
na auditoria anterior. Os IDs desta revisão usam a ordem total de cada
plataforma. O SHA-256 do TSV é
`5a30615858b7fed25bf794584167ca2a4159c05d17d9df27be6e77f9e6695fcc`.
[Parser reutilizado](../../rades/studio_parity.py) ·
[Auditoria anterior](../rades/studio-parity-closure.md)

| Frente | Capacidades presentes | Cobertura parcial que limita o uso | Ausências relevantes |
| --- | --- | --- | --- |
| Automação visual | Canvas, atalhos, rascunho e publicação, exportação, condições, scheduler durável, itens e linhagem. | Execução parcial condicionada à compatibilidade das entradas; replay com recortes; importação e mapeamento dependentes do tipo de nó. | Revisão humana antes de publicar, alguns gatilhos por polling, SDK de workflow e fluxo de release e atualização. |
| Cloudroom no Studio | Chat direto, Chat de workflow, interrupção, side chat, título e propósito, snippets, diagnóstico da instância. | Sessão de harness, reconexão, fila de prompts, filhos, anexos e perfis têm escopos distintos. | Migração de sessão ativa entre máquinas, sincronização de repositórios, previews remotos e aplicativo desktop. |
| Agentes e Hermes | Loop nativo de ferramentas, modelos locais, perfis, memória e skills. A cápsula ACP textual passou na prova isolada. | Compactação, delegação, checkpoints, ciclo de processo, MCP e canais dependem de rota, perfil e controles. | Chamadas de ferramentas em paralelo no loop nativo, servidor ACP do produto, regras de alguns canais, fontes externas de segredos e OpenTelemetry. |
| Operação | SQLite durável por padrão, fila opcional PostgreSQL qualificada em laboratório multi-host, papéis da instância, auditoria, retenção e diagnóstico sanitizado. | Limites por usuário, proteção de histórico, fronteiras de workspace, autorização de reexecução e restauração requerem validação conjunta. | Atualização de release, SSO/SCIM, cofre de segredos e promoção distribuída com alta disponibilidade. |

O índice também registra lacunas fora do núcleo proposto, como apps
nativos, ferramentas multimídia, SDKs, catálogo de plugins e integrações
com serviços terceiros. Hospedagem comercial e troca automática entre
contas pagas estão entre as exclusões do produto. O item não verificado
agrupa Open WebUI, Buzz e Teams pipeline. [Inventário por linha](capability-inventory.tsv)

## 2. Integração entre as superfícies

### Canvas e Chat de workflow

Ambos chegam ao motor Rust e à fila durável. O Chat vinculado valida o
workflow no workspace da conversa, grava a origem da mensagem e retorna
o ID do run. Isso permite convergir histórico, revisão e eventos com o
motor existente. O Chat direto depende de um turno de modelo e tem outro
ciclo de vida. A interface deve indicar o modo e a origem antes de propor
uma operação de recuperação.
[Admissão do Chat de workflow](../../src/studio_chat_api.rs#L698) ·
[Origem do run](../../src/chat_run_origin.rs) · [Rotas](../../src/main.rs)

**I1 — Desconexão e recuperação.** No Chat de workflow em streaming, o
fechamento do canal de resposta provoca cancelamento do run. O stream de
eventos do runtime aceita `Last-Event-ID` ou `after`. A leitura de código
confirma a diferença de semântica entre reconectar um observador e recuperar
a execução. A continuidade após desconexão requer uma decisão de produto
e testes separados para fechar o navegador e cancelar explicitamente.
[Loop do Chat](../../src/studio_chat_api.rs#L1025) ·
[Cursor de eventos](../../src/studio_live_api.rs#L213)

**I2 — Espera, inspeção e replay.** Retomar uma execução em espera,
percorrer visualmente seu histórico e admitir uma nova execução a partir
de falha são três operações. Em lote, o replay usa a revisão e as entradas
salvas, restringe o grafo admitido e consulta recibos de efeitos na mesma
transação. O Canvas e o histórico já expõem operações distintas. A próxima
etapa deve tornar essa distinção legível e compartilhar as razões de
recusa com o Chat, respeitando os caminhos próprios de DLQ.
[Histórico e admissão](../../src/run_history_ops.rs#L411) ·
[Timeline no Canvas](../../web/run-replay.js) ·
[Espera e checkpoint](../../src/workflow_checkpoint_resume.rs) ·
[PR #375](https://github.com/gasparcsneto/Reddington/pull/375) ·
[PR #376](https://github.com/gasparcsneto/Reddington/pull/376)

### Chat ACP e perfil Hermes qualificado

**I3 — Limite entre harness e operador Hermes.** O Chat de harness genérico
usa ACP, configuração do operador e identidade da sessão. Tem uma janela
limitada de eventos ativos, arquivo terminal de metadados e transcript
persistido. O perfil Hermes `acp-text-v1` foi qualificado na rota fixa do
operador, em Ubuntu 26.04 com Bubblewrap, cgroup v2 delegado e bundle selado.
A prova cobriu inferência textual, cancelamento em atividade, recuperação
no mesmo slot e limpeza. Um percurso do Studio até esse perfil requer
integração controlada e critérios de aceitação próprios.
[ADR do harness](../decisions/0024-harness-sessions-in-chat.md) ·
[ADR do Hermes](../decisions/0005-local-effects-and-acp.md) ·
[Arquivo terminal](../../src/harness_event_archive.rs) ·
[Reconexão do Chat](../../web/cloudroom-chat.js#L230) ·
[Ensaio Hermes](https://github.com/gasparcsneto/Reddington/actions/runs/53229033428)

### Autoridade, dados e recibos

**I4 — Contrato de escopo a verificar antes de ampliar o acesso.** A
inspeção de recibos exige owner e um workspace correspondente. A leitura
de eventos de um run tem autenticação de operador e consulta por run;
o filtro por workspace é explícito no ramo que lê eventos do workspace.
Antes de unificar as telas, a equipe precisa fixar a relação entre papel
da instância, contexto selecionado e isolamento de recursos. A leitura
confirma a diferença entre contratos. A autorização efetiva em cenários
entre workspaces depende de testes negativos com fixtures.
[API da timeline](../../src/run_timeline_api.rs) ·
[Stream de execução](../../src/studio_live_api.rs#L282) ·
[Papéis de sessão](../../src/identity.rs#L103)

**I5 — Componentes de segurança reutilizáveis.** Workspaces, revisões,
aprovações e recibos já são componentes distintos. A busca em conversas
compartilhadas exige concessão, workspace, origem certificada e loopback
em escopo definido. Credenciais configuradas usam nomes de variáveis e
há verificações de conteúdo e exportação. A exposição fora de loopback
exige autenticação e proteção de transporte; a proteção em repouso
depende do diretório e da infraestrutura escolhida.
[Busca em conversas](../RELEASE_READINESS.md#search-in-explicitly-shared-workflow-conversations) ·
[Proteção operacional](../OPERATIONAL_PROTECTION.md) ·
[Operação local](../../README.md)

## 3. Usabilidade, estabilidade e desempenho

| Achado | Evidência e efeito no uso | Verificação necessária |
| --- | --- | --- |
| Primeiro uso e descoberta | A CI cobre abrir, executar e editar o Canvas, alternar modos, abrir painéis e usar controles básicos a 390 px. A UI está em inglês. Importação tem prévia e PWA consta ausente. | Ensaiar primeira execução, erro de configuração e retorno a um run. Verificar teclado, foco, nomes acessíveis e legibilidade em desktop e 390 px. |
| Visibilidade de falha e espera | O runtime distingue espera, término e retry. Timeline, recibos, histórico e Chat apresentam estado e ações em superfícies diferentes. | Percorrer sucesso, espera, cancelamento, falha e replay recusado da mesma execução. Verificar se a pessoa consegue identificar o estado persistido e a próxima ação permitida. |
| Compatibilidade e documentação | A base usa SQLite `user_version` 72 e workflows com schema 32. A lista histórica de release cita 60. Textos anteriores também descrevem JMESPath como ausente, enquanto a fase 256 implementou um subconjunto limitado. | Revisar referências da operação atual, testar instalação nova e restauração de snapshots sanitizados das versões suportadas. |
| Estabilidade após reinício | A fila usa transações e fencing. A janela ativa ACP é volátil e o arquivo terminal contém metadados. A UI tem indicação de lacuna nessa janela. | Cobrir desconexão, restart, perda de lease, reabertura e conflito de revisões. Aferir duplicação conforme o efeito e o caminho testado. |
| Desempenho e recursos | O dashboard mede CPU e RSS do processo servidor em Linux; processos separados exigem observação própria. Existem leituras periódicas no stream de execução e SQLite concentra escritas em um escritor. São hipóteses de custo a medir, sem atribuição causal nesta auditoria. | Medir p50/p95/p99 de admissão, conclusão, reconexão e recuperação, além de chamadas à API, RSS por processo e tamanho do banco. Fixar SHA, máquina, build e carga. |

O benchmark histórico de release para 20 nós `set`, SQLite, 4 vCPUs e
dados locais mediu de 8,4 a 10,1 execuções/s e p95 de 143 a 1.015 ms em
configurações diferentes. Outro registro, em debug com um cliente, 20
nós e SQLite WAL FULL, mediu 15,947 a 16,270 execuções/s e p95 de 72,615
a 74,823 ms em três rodadas. São ambientes e cadências de polling
distintos. A revisão atual reutiliza essas referências como histórico.
A latência de interação, a concorrência entre superfícies e a sobrecarga
do fluxo completo permanecem sem medição controlada no SHA auditado.
[Benchmark de release](../RELEASE_READINESS.md#measured-runtime-figures) ·
[Rodadas históricas](../phase-1/evidence/local-performance.json) ·
[Diagnóstico por processo](../../src/process_usage.rs)

## 4. Prioridades e dependências

- **P0 — Diagnóstico e retomada no Studio.** Ligar Canvas e Chat ao
  mesmo run, tornar revisão, origem e escopo visíveis e manter o bloqueio
  para autorizações ou efeitos não reconciliados. A implementação depende
  do contrato de autorização, dos cenários de reinício e da validação no
  navegador.
- **P1 — Operação e percurso Hermes textual.** Melhorar a primeira
  execução, diagnóstico do owner, restauração local e acesso ao estado
  final. O percurso Hermes pelo Studio precisa de aceitação própria e
  de preservar a rota fixa, cgroup, manifesto e políticas de permissão.
- **P2 — Amplitude de integração.** Evoluir mapeamento, importação e MCP
  com contratos e fixtures locais. Usar serviços externos, adicionar
  dependências, ativar uma release ou mudar a custódia de credenciais
  exige decisão e revisão específicas.
- **Coordenação.** Os PRs #375 e #376 estão em rascunho e alteram
  `src/studio_dlq.rs`. Qualquer mudança de admissão ou liquidação dessa
  fila deve ser coordenada antes do desenvolvimento. A documentação
  anterior das 55 fases preservadas serve para confrontar equivalências
  e dependências. A aceitação fica vinculada à árvore nova.
  [Plano proposto](development-plan.md) ·
  [Inventário histórico](../rades/studio-parity-closure.md)

## 5. Proveniência e validação

- A árvore Git `80fbdd8dafd3c5bdceb346379cf0916e3e253c43` da consolidação
  é idêntica à árvore do head `e9d744aef530646b2ce0c56c5a81c208d5c3218c`
  do PR #449. As CIs daquele head passaram, com Rust, lints, Python e
  browser audit. O log de PR registra 1.061 testes Python. A revisão de
  merge não tem um run próprio. A equivalência de árvore vincula a
  cobertura de software aos SHAs efetivamente testados.
  [CI do PR](https://github.com/gasparcsneto/Reddington/actions/runs/53090300953) ·
  [CI do push](https://github.com/gasparcsneto/Reddington/actions/runs/53090270893) ·
  [PR integrado](https://github.com/gasparcsneto/Reddington/pull/449)
- Na revisão auditada, passaram 42 testes Python direcionados de contrato
  e operador e a checagem de sintaxe de 84 módulos JavaScript. A validação
  de navegador vem da CI da mesma árvore. O checkout da auditoria não
  tinha compilador Rust utilizável nem binário atestado no SHA; o resultado
  de usabilidade combina leitura dos fluxos com os smokes já registrados.
- A validação de caminhos abrange as 241 linhas. A inspeção em
  profundidade concentrou-se nos caminhos de integração. As demais
  linhas conservam o status e o nível de evidência da matriz. O plano
  original do RADES permanece encerrado com as 150 evidências preservadas.
