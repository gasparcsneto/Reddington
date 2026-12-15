# Modelo preliminar de ameaças

Ativos protegidos incluem credenciais, conteúdo e memória, definição de workflow, capacidade de executar efeitos, identidade, checkpoints, trilhas e artefatos de plugins. Atores incluem operadores e usuários, provedores externos, dependências, ferramentas, plugins e conteúdo encontrado durante execução. Toda entrada externa recebe proveniência e tratamento de dados de confiança limitada.

| ID | Fronteira e ameaça | Controle proposto | Evidência exigida |
|---|---|---|---|
| S-01 | Browser/API e acesso cruzado a projeto ou tenant | Identidade e autorização por objeto centralizada com propagação ao worker | Negar principal distinto em leitura, exportação, busca e execução |
| S-02 | Inputs de webhook, agente e documento influenciam ações | Dados externos separados de instruções privilegiadas, validação de schema e política fora do LLM | Documento sintético que solicita segredo não ganha capacidade |
| S-03 | Ferramenta declara descrições ou ações perigosas por MCP/plugin | Aprovação ligada ao efeito canônico, escopo por ferramenta e versionamento de catálogo | Mudança de argumento ou aprovação repetida falha antes do efeito |
| S-04 | Executor acessa host, rede, credenciais ou consome recursos | Identidade dedicada, mounts mínimos, rede por política, CPU/memória/tempo limitados e operação auditada | Fixture confinada a diretório e endpoints autorizados; limite de tempo previsível |
| S-05 | Segredos aparecem em exportação, métricas ou erro | Handles opacos, resolução imediata, redação por schema e restrições de export | Valores sentinela ausentes de todos os sinks inspecionados |
| S-06 | Falha de worker causa duplicidade de efeito | Lease com fencing, chave de idempotência, outbox e reconciliação para efeitos externos | Matar worker nos limites de commit e repetir evento sem efeito duplicado em sink simulado |
| S-07 | Persistência de memória insegura | Escopo por identidade, TTL, consentimento, auditoria de origem e exclusão | Busca omite dados de outro escopo e registro expirado |
| S-08 | Dependência ou atualização introduz payload não autorizado | Pin de artefato, SBOM, verificação de proveniência e promoção separada | Pipeline rejeita hash errado e preserva último artefato válido |
| S-09 | Scheduler duplica ocorrência ou esgota recursos | Chave de ocorrência, janela de atraso, cotas por projeto e backpressure | Exercitar DST, retry e backlog no relógio simulado |
| S-10 | Backup e logs expõem dados operacionais | Retenção, acesso mínimo, backup cifrado onde suportado e restauração verificada | Restaurar backup autorizado, verificar permissões e trilha |

A prioridade de implementação futura é S-01 a S-06 junto ao primeiro recorte executável. O RADES desta fase é um ledger local de usuário único, com arquivo local e política de referências públicas. Não compartilhe esse banco como mecanismo multiusuário. [Plano de validação](../../docs/architecture/validation.md)

O contrato do nó MCP puro vincula a aprovação à revisão, ao run, ao nó, à
identidade do operador, ao pacote da fixture e aos digests de esquema e
argumentos. Consumo e lease compartilham uma transação. O modelo exercita
mudança de vínculo, reuso após reinício e perda de resposta. Os testes do
nó real permanecem critérios de implementação. [Contrato e critérios](../../docs/phase-1/mcp-workflow-spec.md)

O contrato de skills locais vincula o texto revisado a digest e revisão.
Concessões por perfil usam geração para invalidar uma admissão antiga
após revogação. O conteúdo chega ao contexto com confiança de dado,
e a política de ferramentas é aplicada fora do modelo. Os ensaios
em memória exercitam acesso cruzado e tentativa de ampliar permissões
por Markdown. [Contrato e critérios](../../docs/phase-1/skills-contract.md)
