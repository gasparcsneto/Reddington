# Recuperação do intermediário PostgreSQL local

A prova abre uma sessão de worker autenticada e adquire um lease para
um workflow sintético de dois nós. O coordenador confirma a admissão.
A fixture para o PostgreSQL 17.12 descartável em modo imediato e mantém
o servidor fechado até que a sessão existente e uma nova tentativa
explícita de inicialização retornem erros sanitizados.

A fixture reinicia o mesmo cluster com os mesmos dados, por socket
Unix e sem listener TCP. A conexão antiga continua inutilizável. O
coordenador e o worker abrem conexões novas de forma explícita. A
chave de idempotência reapresentada devolve a admissão original.
A leitura recupera a identidade autenticada e o epoch original do
lease, seu prazo e o mesmo histórico registrado antes da parada.

Após expirar o lease anterior, a operação tardia recebe `StaleLease`.
O worker reassume a mesma etapa na época e tentativa seguintes. A
execução grava o resultado sintético, uma expiração, uma conclusão
da etapa retomada e o evento terminal. A queda do worker em processo
separado continua coberta pela prova anterior.

```sh
python3 tests/postgres_pure_admission_smoke.py --contract recovery --bin-dir /path/to/postgresql/17/bin
```

A retomada exercitada é local e explícita. A recuperação automática do
serviço, autenticação operacional de processos e coordenação multi-host
dependem de qualificação separada. SQLite permanece o padrão.

[Autoridade de worker](distributed-postgres-authenticated-worker-identity.md) ·
[Prova de perda do worker](distributed-postgres-local-workers.md) ·
[Evidência](evidence/distributed-postgres-local-authority-recovery.json) ·
[Checkpoint](../rades/distributed-postgres-local-authority-recovery-state.json)
