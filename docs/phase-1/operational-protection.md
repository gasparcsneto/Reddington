# Proteção operacional · workers, memória e retenção

Registro de evidências do plano `docs/rades/operational-protection-plan.json`.
O relato técnico completo, com medições e pendências, está em
[OPERATIONAL_PROTECTION.md](../OPERATIONAL_PROTECTION.md).

Este registro é separado. Ele não altera o progresso nem os gates de nenhum
outro plano do RADES, e não trata dos gates do Hermes nem do PostgreSQL
multi-host, que continuam pendentes onde estavam.

Base: `consolidate/v0.1-editor` em `66d39610a61f8175f11a7b503d65c1a47029d1b7`.
Origem das exigências: as notas de supervisão dos PRs
[#216](https://github.com/gasparcsneto/Reddington/pull/216#issuecomment-8079032540) e
[#218](https://github.com/gasparcsneto/Reddington/pull/218#issuecomment-8080139000).
A CI vale pelo SHA exato do PR que traz este arquivo; ela sozinha não é a
prova: cada item abaixo aponta o teste que reproduz o problema ou sustenta a correção.

## Evidência por tarefa

| Tarefa | Evidência |
| --- | --- |
| OP-INSPECT | Tabela de achados A–M em `OPERATIONAL_PROTECTION.md`, seção 1: sete confirmados por leitura, quatro reproduzidos, dois refutados. |
| OP-BASELINE | Binário release de `66d3961` medido com `tests/runtime_benchmark.py` e `tests/streaming_benchmark.py`; números na seção 5. |
| OP-IDENTITY-RACE | No código anterior, 187, 187 e 199 sessões vivas de um membro removido em 400 rodadas. Agora zero: `a_removed_member_never_keeps_a_session_from_a_racing_sign_in`, `a_racing_sign_in_never_keeps_the_old_role`, `a_rotated_token_never_leaves_a_session_behind` em `src/identity.rs`. |
| OP-IDENTITY-ATOMIC | No código anterior, 3 a 4 de 8 entradas sobreviviam a oito `auth-entry --write` paralelos. Agora 8 de 8: `tests/studio_phase50_identity_gate_smoke.py` e `concurrent_writers_of_the_sign_in_file_lose_nothing`. Owner rebaixado: `a_demoted_owner_cannot_finish_a_change_started_as_owner`, `only_a_live_owner_session_changes_members`. |
| OP-AUDIT-TRAIL | `a_change_that_cannot_be_recorded_or_written_changes_nothing`; no smoke, tentativas recusadas e aplicadas aparecem com ator, papel, resultado e motivo, e nenhum token chega ao log. |
| OP-STREAM-REVOCATION | `a_stream_ends_as_soon_as_its_session_is_revoked`, `a_silent_stream_also_ends_when_its_session_is_revoked`; no smoke, o stream do membro removido fecha em menos de 2 s e o do owner continua. |
| OP-RELAY-FENCING | `tests/durable/phase50.rs`: worker ultrapassado, lease expirado, cancelamento, retry, épocas forjadas e escritores em corrida com a troca. `tests/studio_phase50_relay_protection_smoke.py`: worker congelado com `SIGSTOP`, substituído e reativado; suas linhas são recusadas e o texto da nova tentativa é exatamente a resposta do modelo. |
| OP-RELAY-BOUNDS | `a_flooded_relay_queue_stays_inside_its_limits` (62 MiB oferecidos, limite de 256 KiB), `a_full_relay_drops_text_and_keeps_markers`; no smoke, modelo mais rápido que a fila gera `gap` e a saída armazenada fica inteira. |
| OP-RELAY-COMPLETION | `pending_relay_is_exact_per_attempt`; no smoke, worker morto com `SIGKILL` (stream encerra 2,2 a 2,3 s após o cancelamento), worker parado com `SIGTERM` (marca `abandon`), chat por worker externo e setup misto com nove execuções inteiras. |
| OP-RETENTION | `purge_follows_the_retention_policy_without_any_other_activity`, `purged_text_is_no_longer_in_the_live_database_files`, `a_backup_never_contains_relayed_text`, `expired_cache_entries_leave_without_any_cache_access`; no smoke, limpeza após restart e com o sistema ocioso, sem nenhuma requisição. |
| OP-GUARD | `src/ops_guard.rs` e seus quatro testes; no smoke, limite inválido impede a partida do servidor e do worker, e `/api/system/health` traz a seção `protection`. |
| OP-BENCH | Seção 5: fila sem diferença fora do ruído; streaming por worker externo com fim de stream cerca de 0,25 s mais cedo e primeiro token 30 a 60 ms mais cedo em média com modelo de início variável e 16 a 29 ms mais tarde com modelo de início fixo; cerca de 2 MiB a mais de memória por processo; nenhum ganho de tokens alegado. |
| OP-REGRESSION | Suíte Rust, testes Python, todos os smokes de `phase-0.yml` e a auditoria de navegador de 16 passos (`tests/studio_release_e2e.py`) no resultado. |

## Retenção de histórico (Fase 51)

O mecanismo de prazos para chat, traces e auditoria existe e fica desligado por
padrão (`src/history_retention.rs`, `tests/durable/phase51.rs`,
`tests/studio_phase51_history_retention_smoke.py`). A escolha dos prazos
continua sendo do proprietário, por isso `OP-RETENTION-POLICY` permanece
aberta. Execuções e saídas de steps ainda não têm prazo.

## O que fica aberto

As três tarefas com papel `Owner` no plano dependem de decisão do
proprietário e não estão concluídas: criptografia em repouso
(`OP-ENCRYPTION-AT-REST`), prazos de retenção para dados que hoje não expiram
(`OP-RETENTION-POLICY`) e cotas por usuário, agente e workflow (`OP-QUOTAS`).

## Sobre exclusão

A purga remove as linhas, sobrescreve as páginas liberadas (`secure_delete`) e
esvazia o WAL quando nenhuma outra conexão o segura. O teste encontra o texto
nos arquivos antes da purga e não encontra depois. Isso vale para os arquivos
vivos do banco. Não se afirma eliminação irrecuperável: backups anteriores,
snapshots de volume e blocos remapeados pelo dispositivo estão fora do
controle do processo. Descarte criptográfico não existe sem criptografia em
repouso.

## Fase 52: tetos por execução e trava de publicação

Registrada fora do plano `operational-protection` (as tarefas e o digest do
plano não mudam). Cobre dois itens do pedido de auditoria que estavam só
parcialmente atendidos: orçamento de tokens por execução e prevenção de loops
descontrolados. Um workflow e a instância podem limitar tokens, custo e passos
de uma execução; o corte é aritmético, em Rust, a cada chamada de modelo e a
cada passo entregue pela fila. A tarefa `OP-QUOTAS` continua aberta: nada
limita um usuário ou um agente ao longo de várias execuções. Evidências:
`tests/durable/phase52.rs`, `tests/studio_phase52_run_ceilings_smoke.py` e a
seção 9 de `docs/OPERATIONAL_PROTECTION.md`.
