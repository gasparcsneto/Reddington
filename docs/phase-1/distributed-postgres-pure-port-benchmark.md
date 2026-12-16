# Benchmark local dos ports Rust de filas puras

O ensaio executa o mesmo workflow IR 1 manual/set via `WorkflowStore`,
`ExecutionQueue` e `ExecutionEvents`. Cada combinação tem 128 runs
sintéticos, com um campo de 128 bytes e identificador próprio. Cada rodada
confere o resultado, duas etapas com uma tentativa e sete eventos por
run. Três rodadas alternam a ordem dos backends. As conexões dos workers
ficam abertas durante cada rodada.

O SQLite usa WAL e `synchronous=FULL`, como no caminho padrão do produto.
O PostgreSQL 17.12 descartável usa socket Unix, sem rede, e confirma
`fsync`, `full_page_writes` e `synchronous_commit` ativos. O ensaio usa
quatro CPUs de quota e limite de memória de 16 GiB. O mesmo binário de
teste com feature opt-in inclui os dois ports, para comparar os percursos
no mesmo ambiente. Os resultados de debug e release são separados.

## Medições

A admissão mede a chamada até seu retorno após commit. A latência total
vai do início da admissão à conclusão confirmada do nó terminal. Como
todos os runs são admitidos antes da execução, ela inclui essa espera para
cada run. A vazão mede o esvaziamento da fila, da barreira de início ao
retorno dos workers. A CPU e o RSS são amostrados antes das admissões e
depois da execução, antes da verificação individual das saídas. Consumo
de CPU é medido em ticks do Linux. O RSS do servidor soma seus processos
residentes e pode incluir páginas compartilhadas mais de uma vez.

Medianas de três rodadas por combinação. As 24 rodadas verificaram 3.072 runs e 21.504 eventos. A CPU soma admissão e esvaziamento.

| Build | Port | Workers | Admissão p50 (ms) | Admissão p95 (ms) | Total p50 (ms) | Total p95 (ms) | Runs/s |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| debug | sqlite | 1 | 0.524 | 0.662 | 371.666 | 438.119 | 287.162 |
| debug | sqlite | 4 | 0.625 | 0.802 | 395.125 | 460.761 | 202.511 |
| debug | postgres | 1 | 1.790 | 2.162 | 923.081 | 1074.335 | 117.718 |
| debug | postgres | 4 | 1.912 | 2.301 | 990.185 | 1129.909 | 111.622 |
| release | sqlite | 1 | 0.416 | 0.546 | 225.968 | 259.371 | 486.741 |
| release | sqlite | 4 | 0.368 | 0.483 | 231.050 | 268.572 | 241.318 |
| release | postgres | 1 | 1.126 | 1.370 | 827.146 | 947.173 | 133.369 |
| release | postgres | 4 | 1.128 | 1.333 | 644.158 | 778.514 | 163.036 |

| Build | Port | Workers | CPU cliente (s) | RSS cliente final (MiB) | CPU PostgreSQL (s) | RSS PostgreSQL final (MiB) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| debug | sqlite | 1 | 0.380 | 10.21 | — | — |
| debug | sqlite | 4 | 0.410 | 11.54 | — | — |
| debug | postgres | 1 | 0.580 | 7.70 | 0.620 | 83.20 |
| debug | postgres | 4 | 0.670 | 8.00 | 0.700 | 126.80 |
| release | sqlite | 1 | 0.190 | 7.62 | — | — |
| release | sqlite | 4 | 0.200 | 8.96 | — | — |
| release | postgres | 1 | 0.190 | 4.94 | 0.760 | 83.33 |
| release | postgres | 4 | 0.180 | 5.31 | 0.640 | 126.64 |

As médias operacionais e percentis da rede exigem ensaio próprio. As
provas de recuperação de [processo](distributed-postgres-local-workers.md)
e [banco](distributed-postgres-local-authority-recovery.md) têm carga e
definições de tempo separadas. SQLite segue padrão.

## Reprodução

```sh
CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_INCREMENTAL=0 \
  python3 tests/pure_queue_runtime_benchmark.py --bin-dir /path/to/postgresql/17/bin \
  --jobs 128 --rounds 3 --output pure-port-results.json
```

[Rodadas e digests](evidence/distributed-postgres-pure-port-benchmark.json) ·
[Parecer](distributed-postgres-lab-qualification-review.md) ·
[Checkpoint](../rades/distributed-postgres-pure-port-benchmark-state.json)
