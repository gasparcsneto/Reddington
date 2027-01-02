# Encerramento operacional do RADES

**2 de janeiro de 2027. 150 tarefas planejadas, 150 concluídas e zero
bloqueios do plano.** O checkpoint preserva uma referência de evidência por
tarefa e reúne contratos, implementação, testes, medições e provas operacionais.
O `plan_digest` preserva o plano original. O campo `closure` fixa o checkpoint
anterior, o estado do despacho e o digest do índice de evidências.
[Plano original](distributed-postgres-multihost-experiment-spec-plan.json) ·
[Checkpoint final](distributed-postgres-multihost-experiment-spec-state.json)

## Capacidades entregues

| Área | Capacidade e evidência |
| --- | --- |
| Coordenação do desenvolvimento | Plano por dependências, elegibilidade, reservas, leases, checkpoints, atestação de CI e retomada controlada. O handoff do plano encerrado retorna `next_task: null`. [Handoff](../../rades/handoff.py) · [Ledger](../../rades/ledger.py) |
| Workflows e Studio | Motor Rust e fila durável com SQLite, publicação versionada, condições, espera, junções, lotes e subworkflows. O Studio edita, inspeciona, importa, exporta, compara e restaura revisões dentro dos contratos implementados. [Ciclo de revisões](../phase-1/workflow-revision-lifecycle-qualification.md) · [Fila distribuída opcional](../phase-1/distributed-queue-contract.md) |
| Perfis, inferência e ferramentas | Inferência local com streaming e orçamento de contexto; memória com retenção, busca e compartilhamento autorizado; skills versionadas; execução MCP de passos puros com aprovação vinculada ao workflow. [Contexto por perfil](../phase-1/studio-profile-context.md) · [Memória compartilhada](../phase-1/studio-memory-sharing.md) · [MCP no Studio](../phase-1/studio-mcp-workflow.md) |
| Hermes ACP | Turno de texto real em sandbox com bundle selado, cgroup v2, cancelamento ativo, recuperação no mesmo slot e limpeza. Primeiro turno e turno recuperado produziram 11 tokens de saída cada. [Prova operacional](../phase-1/hermes-acp-hosted-qualification.md) |
| PostgreSQL opcional | O laboratório multi-host passou nas 21 repetições H1–H7 em dois runners independentes, com rota privada, mTLS, identidades segregadas, recuperação, idempotência, capacidade e limpeza. [Prova operacional](../phase-1/evidence/distributed-postgres-tailnet-qualification.json) |

## Limites e condições de operação

- SQLite é a persistência padrão. A prova PostgreSQL cobre workloads
  sintéticos autorizados do port puro. O caminho de promoção distribuída
  depende dos requisitos de implantação, de capacidade e de operação.
- O Hermes foi qualificado para o perfil textual `acp-text-v1`, em Ubuntu
  26.04 hospedado, com Bubblewrap, cgroup v2 delegado, bundle somente leitura
  e manifesto aprovado. Os limites ativos foram 1 CPU, 2 GiB, zero swap, 64
  PIDs e scratch privado de até 64 MiB. A ativação geral em perfis e os
  demais modos do Hermes têm seus próprios controles de implantação.
- A validação funcional se aplica aos contratos e cenários documentados.
  A matriz do Studio mede cobertura por capacidade e a publicação de
  versões é uma decisão separada do proprietário.
- O encerramento foi realizado em branch própria e PR em rascunho. A
  automação **Retomar desenvolvimento do RADES** foi pausada. A
  **Supervisão Reddington** permanece na função informativa sobre PRs e CI.
  Autorizações para novas tarefas de desenvolvimento pertencem à próxima
  etapa.

## Credenciais e controles administrativos

| Item | Situação e origem |
| --- | --- |
| Token temporário de instalação | Revogação comprovada pelo recibo do lançador. |
| `RADES_HERMES_APP_PRIVATE_KEY` | Exclusão do secret do Environment confirmada pelo proprietário. |
| Instalação dedicada do GitHub App | Suspensão confirmada pelo proprietário. |
| Última chave privada | Retida pela exigência de substituição reportada pelo proprietário. Nenhuma credencial substituta foi criada. |
| Reativação | Requer autorização expressa do proprietário e rotação da chave privada antes da reativação. |

[Recibo do lançador](https://github.com/gasparcsneto/Reddington/actions/runs/53226742959) ·
[Registro sanitizado](../phase-1/evidence/hermes-acp-hosted-qualification.json)

## Verificação e rastreabilidade

- O ensaio Hermes passou no SHA de candidato
  `973ad4008b163efb6624846060e364ef112cfbaa`. A CI do mesmo SHA foi
  `53225509269` e a comparação de réplicas foi `53225484498`.
- O ensaio PostgreSQL passou no SHA
  `42c1baf0d83ee6ac1faf8011d5dad1db068449c0`, run `53215176488`.
  O checkpoint de 149 tarefas foi validado pela CI `53215765025`.
- O checkpoint de 150 tarefas anterior a este registro administrativo,
  `2ca06db2c2398a8ebebdc8deb002e9b922e54427`, passou na CI `53229949122`
  e foi atestado por `rades.handoff --pr 458`. O fechamento administrativo
  e este relatório são versionados no mesmo PR, com nova CI no SHA exato.
- A main protegida foi conferida em
  `482b9758412aa69b144ed113d7162fce90e5cd86`. A revisão inclui
  `git fsck --full --no-dangling HEAD` e a conferência das 150 referências
  em arquivos rastreados.

[PR de encerramento](https://github.com/gasparcsneto/Reddington/pull/458) ·
[Próxima etapa proposta](reddington-next-stage-proposal.md)
