# Medição comparável do substrato de filas

O ensaio usa SQL direto em SQLite e PostgreSQL no mesmo executor. Cada
job carrega 128 bytes sintéticos e tem três commits duráveis, com admissão,
claim e conclusão. A transação de cada passo persiste seu evento. Os
workers usam conexões persistentes e executam o mesmo número de jobs.
O teste verifica IDs concluídos únicos, payloads, epochs e cardinalidade
dos eventos. O resultado mede o substrato SQL fora do motor de workflows.

## Condições de reprodução

- 128 jobs por combinação, com um e quatro workers e três rodadas. A ordem
  dos backends alterna entre as rodadas. Cada combinação cria um schema
  vazio e mantém as conexões abertas apenas durante a rodada.
- SQLite em processo com WAL, `synchronous=FULL`, `foreign_keys=ON` e
  `busy_timeout` de 3 s. PostgreSQL 17.12 em socket Unix privado, com
  `fsync`, `full_page_writes` e `synchronous_commit` ativos. A política do
  banco é conferida pelo ensaio.
- O tempo por admissão inclui seu commit. O tempo de claim a conclusão
  inclui duas transações, segregadas da admissão. A medição cliente inclui
  o caminho em processo do SQLite e o driver mais o socket no PostgreSQL.
  Os p95 são calculados pelo método inclusivo com 100 quantis por rodada.
- O caso separado de recuperação começa com um worker que confirma um
  lease de 250 ms e desconecta. Outro worker retoma depois da expiração;
  o resultado mede desconexão, espera, conexão e concessão. O teste recusa
  um fechamento atrasado e verifica a ordem dos eventos. A parada do
  banco já foi provada em cenário independente de correção.
- CPU e RSS do cliente são coletados no processo do harness. Para
  PostgreSQL, o relatório usa `pg_stat_activity` e o PID do postmaster
  para identificar os processos do cluster. CPU e RSS são comparados
  quando esse conjunto de PIDs se mantém estável. O RSS somado pode
  incluir memória compartilhada várias vezes. O SQLite em processo
  aparece nos contadores de CPU e RSS do cliente.

O executor Linux x86_64 tinha cinco CPUs visíveis, quota de quatro CPUs
e limite de memória de 16 GiB. O ensaio usa os dois bancos locais.
Uma comparação de regressão do runtime precisa de fixtures de ponta a
ponta separadas.

## Amostras

Os valores abaixo são medianas de três rodadas de 128 jobs por
combinação. Os percentis de latência são calculados dentro de cada
rodada antes de calcular a mediana. As 12 rodadas somaram 1.536 jobs
concluídos com IDs distintos dentro de cada banco e 4.608 eventos. Cada
rodada verificou ainda a recusa do fechamento atrasado na recuperação
separada. O teste não observou erro ou timeout nas rodadas completas.

A primeira checagem curta parou antes das amostras completas porque o
executor não expõe a lista de filhos em `/proc/<pid>/task/<pid>/children`.
A coleta passou a usar `pg_stat_activity` e o PID do postmaster. A
checagem de oito jobs por combinação passou após a correção. Os dados
abaixo vêm somente das rodadas completas posteriores.

O primeiro candidato da CI acrescentou um apontamento ao ADR 0003 e
acionou a verificação do SHA-256 da evidência histórica. A correção
restaurou o ADR ao arquivo atestado pela Continuidade 002. Este relatório
registra o novo ensaio em separado.
[CI inicial](https://github.com/gasparcsneto/Reddington/actions/runs/49724062022) ·
[ADR 0003](../decisions/0003-execution-queue-comparison.md)

| Banco | Workers | Admissão p95 (ms) | Claim à conclusão p95 (ms) | Conclusões/s | CPU cliente (s) | CPU servidor (s) | RSS cliente (KiB) | RSS agregado PostgreSQL (KiB) | Retomada (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| sqlite | 1 | 0.364 | 0.690 | 2141.720 | 0.028 | — | 30184 | — | 251.061 |
| sqlite | 4 | 0.462 | 0.829 | 1325.756 | 0.034 | — | 30300 | — | 251.467 |
| postgresql | 1 | 0.643 | 1.446 | 894.032 | 0.076 | 0.050 | 30144 | 69404 | 250.804 |
| postgresql | 4 | 3.426 | 7.755 | 743.103 | 0.292 | 0.080 | 30248 | 110644 | 251.695 |

## Comando

O driver Python psycopg foi carregado de um diretório temporário. Os
pacotes Debian foram conferidos com SHA-256 a partir do mesmo índice
assinado usado na preparação do PostgreSQL. O ensaio registra a versão do
SQLite do intérprete e do libpq usado pelo cliente. A execução usou
namespace de rede isolado com um único cluster PostgreSQL descartável
por rodada.

```sh
PYTHONPATH=<prefixo-do-driver>/usr/lib/python3/dist-packages PSYCOPG_IMPL=python \
  /usr/bin/python3 tests/distributed_queue_benchmark.py --bin-dir <binários-do-postgresql> \
  --jobs 128 --rounds 3
```

[Amostras e proveniência](evidence/distributed-queue-comparable-benchmark.json) · [CI do SHA de base](https://github.com/gasparcsneto/Reddington/actions/runs/49722486568) · [Checkpoint](../rades/distributed-queue-comparable-benchmark-state.json)
