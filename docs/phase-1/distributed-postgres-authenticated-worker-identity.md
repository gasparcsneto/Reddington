# Identidade autenticada de worker no PostgreSQL local

O intermediário experimental abre duas conexões ao mesmo socket Unix.
A identidade da conexão de worker vem de `session_user` e precisa
pertencer ao grupo de autorização do laboratório. O papel coordenador
executa as mutações, com o principal autenticado gravado na concessão.
Heartbeat, conclusão e falha usam o principal da sessão e a autoridade
temporal do banco depois dos locks. A autorização do papel é conferida
a cada operação no intermediário.

A prova abre dois papéis autenticados em um PostgreSQL 17.12 descartável.
Cada papel adquire uma etapa própria. Quando uma sessão apresenta os
dados da concessão alheia, as três mutações retornam `StaleLease` e
preservam prazo, titular, saída e eventos. A sessão legítima renova e
conclui sua etapa. Outra sessão termina sua própria execução pelo
caminho de falha. O port geral do laboratório tampouco aceita mutar
leases vinculados a outro contexto. Remover a associação ao grupo
recusa novas operações da sessão existente.

```sh
python3 tests/postgres_pure_admission_smoke.py --contract identity --bin-dir /path/to/postgresql/17/bin
```

A fixture mapeia papéis distintos ao UID de teste. A prova cobre
identidades lógicas separadas, alterações de autorização e conexões
reais no banco. O próximo recorte qualifica o ciclo de vida do
intermediário real sob perda de conexão e parada do banco. O produto
continua com SQLite como padrão.

[ADR 0032](../decisions/0032-optional-postgres-queue-adapter.md#sessão-autenticada-de-worker-no-laboratório) ·
[Evidência](evidence/distributed-postgres-authenticated-worker-identity.json) ·
[Checkpoint](../rades/distributed-postgres-authenticated-worker-identity-state.json)
