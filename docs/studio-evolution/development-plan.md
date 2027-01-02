# Plano proposto de evolução do Reddington Studio

**Para aprovação do proprietário.** Base de planejamento
`consolidate/v0.1-editor` em `d9c6adb6efcf25b19e2dd39dd7b5e5cdf7456f3b`.
A primeira decisão é autorizar ou redefinir o lote de diagnóstico e
retomada. Os IDs abaixo identificam dependências de planejamento. O
plano original e as 150 evidências do RADES permanecem encerrados.
[Auditoria integrada](integrated-audit.md) ·
[Inventário](capability-inventory.tsv) ·
[Encerramento preservado](https://github.com/gasparcsneto/Reddington/pull/458)

## Objetivo e recorte inicial

Uma pessoa deve conseguir criar ou importar um workflow local, publicar
uma revisão, executar pelo Canvas ou pelo Chat vinculado, localizar o
run e decidir com segurança se pode aguardar, cancelar, retomar ou
solicitar replay. O primeiro recorte usa um grafo puro com entrada
salva, espera durável e saída verificável. A política existente continua
a bloquear replay diante de efeitos pendentes, incertos ou confirmados.
Quando a intenção for apenas rever o histórico, apresentar a ação como
inspeção da timeline.

O Canvas e o Chat compartilham o motor Rust, a fila SQLite, o identificador
do run e as proteções de revisão e workspace. O produto continua com
execução Cloud Only nesta linha de trabalho, referências de credenciais por
nome de variável e serviços de teste locais no runner. PostgreSQL
distribuído, Redis e serviços pagos ficam fora das dependências do recorte.

## Lotes e critérios de conclusão

| Lote | Prioridade | Dependência de entrada | Resultado observável |
| --- | --- | --- | --- |
| L0 — Contratos e baseline | P0 | Aprovação do primeiro lote | Contrato de identidade, estado, cursor e autoridade publicado; baseline documentada em fixtures reproduzíveis. |
| **L1 — Diagnóstico e retomada no Studio** | **P0** | L0 validado | O mesmo run, revisão e motivo de bloqueio no Canvas e no Chat. Reconexão, retomada do recorte puro e cancelamento seguro demonstrados em navegador e runtime. |
| L2 — Operabilidade e desempenho | P1 | Trabalho de diagnóstico em paralelo com L0; verificação da jornada integrada após L1 | Primeiro uso e restauração exercitados; referências de desempenho comparáveis e limites de observabilidade explícitos. |
| L3 — Percurso textual Hermes governado | P1 condicionado | Contratos de L0, estado do L1 e autorização de ativação específica | Perfil textual autorizado é verificável no Studio, com cgroup, manifesto, limites e cancelamento do ensaio. |
| L4 — Mapeamento e integrações prioritárias | P2 | Contratos de L0; testes integrados após L1; definição independente para dependência externa | Importação explica incompatibilidades, mapeamento é pré-visualizável e as integrações recebem evidências por contrato e ambiente. |
| L5 — Candidatura a uma release local | P2 condicionado | L1 e L2 aceitos, escopo de L3/L4 definido pelo proprietário | Matriz, guia do operador, recuperação e inventário de limites são conferidos no SHA exato. Release, publicação e tag exigem decisão própria. |

### L0 — Contratos e baseline

| Tarefa | Entrega | Critério objetivo |
| --- | --- | --- |
| L0.1 — Estados e autoridade | Inventariar contratos atuais Canvas, Chat direto, Chat de workflow, ACP e fila. Fixar identidade de run, workspace, revisão, estados visíveis, cursores e operação permitida por papel. | Revisar exemplos de sucesso, cancelamento, espera e falha. Duas fixtures de workspace cobrem leitura de eventos, recibos e histórico com papéis e resultados autorizados explícitos. |
| L0.2 — Casos de uso e baseline | Escolher o workflow puro de referência e registrar as consultas e smokes existentes que cobrem seus casos. Fixar revisão, entrada, limites, relógio, ambiente, build e versões. | O cenário é reproduzível em Cloud sem contas externas e separa expectativa de resultado medido. Vincular provas de UI e runtime ao mesmo ID de caso. |
| L0.3 — Coordenação de alterações | Comparar PRs ativos e soluções históricas nos caminhos tocados; priorizar reutilização. | Cada alteração planejada tem proprietário, SHA-base, arquivos e dependência. Mudança que sobreponha PR #375 ou #376 tem decisão explícita de coordenação antes do trabalho. |

### L1 — Diagnóstico e retomada no Studio

- **L1.1 — Leitura compartilhada**, após L0.1. Reusar as consultas de
  estado, inputs fixados, timeline e recibos. Expor revisão, fonte do run,
  estado persistido, tentativa e razões de elegibilidade em formato
  estável. Em testes de servidor, uma mesma execução devolve a mesma
  decisão após reabertura, e uma identidade sem acesso fica sem acesso
  ao dado e à ação. Preservar a distinção entre recibo consultável e ação
  de recuperação.
- **L1.2 — Percurso Canvas ↔ Chat**, após assinar o contrato de L1.1.
  Mostrar o mesmo run e seu estado persistido nas duas superfícies,
  com comandos distintos para inspecionar timeline, retomar espera e
  reproduzir falha. O teste Chromium abre pelos dois pontos de entrada,
  aponta para o mesmo run e confirma rótulos de espera, modo de Chat
  e recusa de replay no workspace correto.
- **L1.3 — Cursor e encerramento**, após L0.2 e alinhado com L1.1.
  Separar desconexão de observador, ação Cancelar e retomada do
  recorte puro. Definir se a persistência da execução será opt-in no
  Chat ou o padrão do recorte autorizado. Exercitar perda de navegador,
  reinício do servidor e perda de lease. Cada teste deve provar que os
  eventos mantidos mantêm a ordem, duplicatas de sequência são ignoradas
  e lacunas ficam explícitas. O cancelamento produz o estado terminal
  esperado e impede saídas tardias de uma tentativa antiga.
- **L1.4 — Replay seguro e recusa informativa**, depois de L1.1 e L1.3.
  Usar revisão e inputs fixados e reaproveitar as guardas existentes.
  Para o recorte sem efeitos, duas requisições concorrentes com a mesma
  intenção identificada levam a uma única admissão. Com recibo pendente,
  incerto ou confirmado, a fixture confirma recusa e ausência de um
  novo efeito. Registrar a escolha de identidade da intenção e de
  retenção antes de expandir os caminhos. O trabalho de DLQ fica sujeito
  à coordenação indicada em L0.3.
- **L1.5 — Aceitação integrada**, após L1.2 a L1.4. Testar sucesso, espera,
  desconexão, restart, cancelamento e replay recusado nas superfícies
  aplicáveis. Verificar o isolamento entre workspaces e a preservação de
  workflows compatíveis já salvos. Atualizar as linhas N8N-010, N8N-011
  e CLOUD-006 de acordo com o escopo demonstrado e publicar a evidência
  no SHA exato.

### L2 — Operabilidade e desempenho

| Tarefa | Entrega | Critério objetivo |
| --- | --- | --- |
| L2.1 — Primeira operação local | Documentar e exercitar criar/importar, executar, resolver um erro de configuração, localizar a execução e entender uma recusa. | A jornada Chrome passa em desktop e 390 px, com navegação por teclado e mensagens identificáveis; a mesma fixture pode ser usada por alguém sem conhecer o código. |
| L2.2 — Diagnóstico e restauração | Reutilizar diagnósticos por processo, reforçar escopo dos relatórios e praticar restauração local de uma base sanitizada. | O diagnóstico owner-only omite segredos, prompts e caminhos sensíveis. Backup e restauração preservam registros e referências da fixture em ambiente isolado. |
| L2.3 — Medir e limitar custo | Coletar ao menos três rodadas antes e depois na mesma configuração. Medir p50/p95/p99, amostras, vazão, RSS do servidor e dos workers, CPU, tamanho do SQLite/WAL, frequência de polling e tempo de recuperação. | As três rodadas e suas dispersões ficam registradas por SHA e configuração. Intervenção que piora p95 ou RSS em mais de 10% além da variação observada exige explicação e revisão antes da promoção. Esse limiar é uma proposta para aceite, não uma medição existente. |

### L3 — Percurso textual Hermes governado

- **L3.1 — Diagnóstico do perfil.** Informar no Studio se os
  pré-requisitos do perfil textual estão presentes, sem executar o
  bundle no diagnóstico. Uma fixture incompatível apresenta uma razão
  específica e a rota só oferece a ação quando o executor, o perfil
  e o manifesto satisfazem o contrato aprovado.
- **L3.2 — Piloto isolado com autorização própria.** Reutilizar a rota
  fixa do operador, sem registrar comandos, caminhos ou credenciais
  pela API. Em runner Cloud autorizado, evidenciar um turno textual,
  cancelamento durante geração, recuperação do slot e limpeza, com
  isolamento e limites efetivos. Confirmar no Studio o vínculo entre
  sessão, estado e autoridade; guardar as evidências no SHA da
  integração. Qualquer reativação do App dedicado requer autorização
  expressa e rotação da chave. O lote trata a UI e sua integração; a
  aprovação anterior do ensaio permanece vinculada ao run original.

### L4 — Mapeamento e integrações prioritárias

- **L4.1 — Mapeamento legível.** Completar a prévia de entrada, origem e
  compatibilidade do recorte local de expressões e importação. Fixtures
  verificam equivalência entre preview, execução no Canvas e execução
  de workflow pelo Chat para os mesmos dados. Campos sensíveis seguem
  protegidos. N05 mantém as funções e o JMESPath limitado já integrados;
  um avaliador JavaScript ou Luxon tem revisão própria de dependência e
  execução.
- **L4.2 — MCP e conectores com contratos.** Usar fixtures locais para
  comparar manifesto, entrada, saídas, autorização e diagnóstico de
  conexões MCP. A prova inclui uma ferramenta permitida e uma recusa,
  com logs sanitizados e efeitos limitados. A qualificação com serviços
  reais, novos escopos de OAuth ou segredos tem aprovação própria.
- **L4.3 — Decisões adiadas de produto.** Organizar ausências que não
  bloqueiam a jornada central em hipóteses separadas. Desktop/PWA,
  scripts arbitrários, serviços externos de observabilidade, conectores
  pagos, cofre de segredos e alta disponibilidade exigem evidência de
  necessidade e análise de custo, licença e operação antes de novo lote.

### L5 — Evidência de candidatura, sem publicar

- **L5.1 — Revisar os requisitos de uso.** Consolidar testes de instalação,
  backup, restauração, trechos de UX e evidência de compatibilidade,
  incluindo dados anteriores que o produto declara suportar.
- **L5.2 — Fixar a decisão de release.** Para cada capacidade oferecida,
  publicar escopo de operação, limitações e prova por SHA. O proprietário
  decide sobre release, versionamento e eventual integração na main
  em uma autorização específica.

## Paralelização e integração

Depois de L0.1, um implementador pode cuidar do contrato de runtime
e da prova de recuperação de L1.1/L1.3, enquanto outro prepara o percurso
visual e os testes de L1.2 contra o contrato combinado. O teste de
aceitação L1.5 depende dos dois. Um terceiro trabalho independente pode
ser a medição e a documentação de L2, com cenários e arquivos de teste
próprios. L3 começa a inspeção do executor por documentação e fixtures;
a integração autenticada depende da decisão e do contrato. L4.1 e L4.2
podem avançar em trilhas diferentes depois que a mesma disciplina de
escopo, diagnóstico e fixtures estiver acordada.

Os arquivos de autenticação, admissão, efeitos, storage e handlers
compartilhados devem ter uma revisão coordenada. Mudanças na transação
de replay e no tratamento de recibos entram no mesmo ramo de runtime.
A equipe deve evitar duas implementações concorrentes do mesmo
comportamento e duas baterias completas no mesmo checkout ou executor.
Antes de integrar, conferir dependências, revisão do PR, testes de
regressão e CI do candidato exato.

## Riscos e gates

| Risco | Contenção proposta | Gate |
| --- | --- | --- |
| Confundir observar, cancelar, retomar e reexecutar | Estados e comandos explícitos e testes por cenário e superfície. | L0.1, L1.2 e L1.3 |
| Repetir um efeito ou substituir uma tentativa | Reutilizar recibos, idempotência e fencing; negar autosseleção de replay em caso incerto. | L1.4 |
| Expor dados de outro workspace ou credenciais | Fixar papéis e escopo no contrato, validar APIs e UI e conferir export/diagnóstico sanitizado. | L0.1, L1.5 e L2.2 |
| Desempenho degradado por polling e retenção | Cursor, páginas e limites de dados explícitos; medir o percurso inteiro antes de promover. | L2.3 |
| Ampliar autoridade do ACP ou usar credencial antiga | Identidade e manifesto verificados, Sandbox ativo e decisões de autorização separadas. | L3.2 |
| Duplicar trabalho ou chamar estimativa de evidência | Conferir PRs, preservar códigos de recorte e medir no SHA integrado. | L0.3 e cada integração |
| Criar despesa, dependência ou condição de implantação implícita | Fixtures locais, CI hospedada já disponível e revisão explícita de mudanças externas. | L4 e L5 |

Os testes direcionados acompanham cada recorte. A bateria completa de Rust,
Python, smokes e navegador roda no candidato final de cada lote. A
cobertura só muda na matriz quando todos os requisitos da linha tiverem
evidência de aceitação. A próxima ação prevista é a decisão do proprietário
sobre L0 e L1. Nenhum lote está autorizado para implementação por este plano.
