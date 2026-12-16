# Linha de base de desempenho local

O experimento mede o candidato qualificado em Rust com SQLite local e
sem serviços externos. As amostras brutas registram SHA, toolchain,
arquitetura, CPUs visíveis e perfil de build. Cada rodada abre um banco
novo e executa 30 workflows sintéticos. Há dois cenários, com 20 nós e
um cliente, e com 100 nós e quatro clientes. A ordem dos builds alterna
entre as três rodadas e as medições rodam em sequência no mesmo executor.
O gerador `workflow()` do benchmark cria uma cadeia linear com um
gatilho manual seguido por nós `set` que produzem `checked: true`.
O Studio reaproveita essa fixture e atribui posições em uma grade.

O SQLite do processo usa `journal_mode=WAL`, `synchronous=FULL`,
chaves estrangeiras ativas e `busy_timeout` de 3 segundos. A checagem
do cgroup do mesmo executor durante a validação adicional encontrou
cinco CPUs visíveis, quota de 400.000 µs a cada 100.000 µs, equivalente
a quatro CPUs, e limite de memória de 16 GiB. As amostras originais
registraram a afinidade visível. A quota e o limite foram registrados
na checagem complementar.

`tests/runtime_benchmark.py` mede inicialização até o bind anunciado,
latência observada pelo cliente por polling de 20 ms, throughput, CPU
do processo Rust, RSS antes e depois da carga e crescimento agregado do
arquivo SQLite, WAL e SHM. A verificação de reinício inclui abrir e
consultar um run persistido e encerrar o processo. Ela mede uma parada
grácil, enquanto a recuperação após interrupções abruptas segue nos
testes de resiliência.

A latência observada inclui admissão HTTP, espera em fila, execução e
visibilidade do estado terminal no próximo polling. A amostra de latência
interna está indisponível. A vazão usa 30 conclusões sobre o tempo total de
cada rodada. Cada consulta exige estado `succeeded` e o valor `checked`
no último nó. A consulta depois do reinício verifica novamente o mesmo
run. Um erro ou timeout encerra a execução do benchmark com falha.

`tests/studio_benchmark.py` mede desde o início da navegação até dois
frames após a montagem das conexões. São cinco amostras para cada
combinação de 20 ou 100 nós, 1440 × 900 ou 390 × 844 e build debug ou
release. A métrica inclui navegação e a espera do Playwright.

A carga usa nós determinísticos. O benchmark de tokens
do piloto ICM fica na evidência específica de inferência. A comparação
de infraestrutura distribuída precisa de ensaio separado com garantias
equivalentes de confirmação, recuperação e fencing de leases.

## Resultado local

Os números abaixo são medianas de três rodadas por cenário. As colunas
p50 e p95 são as medianas dos respectivos percentis de cada rodada.
Cada p95 usa 30 observações ordenadas com interpolação pelo método
inclusivo de `statistics.quantiles(..., n=20, method="inclusive")`.
Os resultados descrevem as amostras sintéticas do motor local.

| Build | Nós / clientes | Init (ms) | Latência p50 / p95 (ms) | Runs/s | CPU (s) | RSS final (KiB) | Crescimento SQLite (bytes) | Reinício (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Debug | 20 / 1 | 30,53 | 82,67 / 94,54 | 11,97 | 1,25 | 21.864 | 4.316.600 | 13,27 |
| Release | 20 / 1 | 17,86 | 65,43 / 68,13 | 16,00 | 0,59 | 12.232 | 4.316.600 | 6,93 |
| Debug | 100 / 4 | 31,31 | 1.290,41 / 1.433,54 | 3,09 | 9,31 | 24.124 | 4.988.128 | 15,63 |
| Release | 100 / 4 | 17,24 | 619,82 / 648,25 | 6,47 | 3,19 | 14.928 | 4.996.344 | 7,71 |

| Studio | Nós | Desktop (ms) | Smartphone (ms) |
| --- | ---: | ---: | ---: |
| Debug | 20 | 133,28 | 115,56 |
| Release | 20 | 116,56 | 116,01 |
| Debug | 100 | 133,58 | 133,45 |
| Release | 100 | 117,03 | 116,38 |

O cenário de 100 nós elevou o p95 local do runtime em ambos os builds.
O tamanho e a concorrência mudam juntos nesse cenário, então o teste não
isola o efeito de cada variável. Os tempos do navegador neste recorte
incluem a automação e não isolaram paint ou layout do restante da carga.

Os 12 lotes originais completaram 360 submissões com zero erros ou timeouts
observados. O formato original preserva o total de conclusões por lote,
com contagem explícita de IDs distintos indisponível. Uma checagem de
quatro submissões para cada combinação de build e carga registrou quatro
IDs distintos em cada um dos quatro bancos novos, com zero erros ou
timeouts. Cada caso voltou a consultar uma execução depois de reabrir seu
banco. Os resultados dessa checagem ficam fora dos percentis acima.
[Evidência complementar](evidence/local-performance-baseline-checks.json)

O campo `provider_token_usage` é `null` porque as fixtures executam
nós determinísticos e nenhum provedor foi invocado. A medição de
tokens do piloto ICM permanece na trilha própria.

## Reprodução

Compile o SHA com `cargo build --locked --offline` e
`cargo build --locked --offline --release`, usando os perfis Cargo
debug e release. Execute o primeiro bloco de medições em três rodadas
e alterne a ordem dos perfis. O runner local usou Rust 1.92.0 em Linux
x86_64. Guarde cada saída JSON separadamente.

```bash
for profile in debug release; do
  python3 tests/runtime_benchmark.py --build "$profile" --runs 30 --nodes 20 --concurrency 1
  python3 tests/runtime_benchmark.py --build "$profile" --runs 30 --nodes 100 --concurrency 4
done
for profile in debug release; do
  REDDINGTON_TEST_BIN="target/$profile/reddington" python3 tests/studio_benchmark.py
done
```

O segundo bloco executa os cinco carregamentos de cada configuração uma vez por perfil.
O SHA-256 do arquivo bruto é `3daad1a67730f856c2e95744ca805c4814861b257fee6ccb5a6489e64764ede2`. As próximas medições
podem isolar tamanho e concorrência e usar as mesmas garantias de persistência
no ensaio distribuído. SQLite continua como referência para o produto local.

[CI do SHA medido](https://github.com/gasparcsneto/Reddington/actions/runs/49716678020) · [Amostras no GitHub](https://github.com/gasparcsneto/Reddington/pull/143#issuecomment-7759079919) · [Critérios de supervisão](https://github.com/gasparcsneto/Reddington/pull/143#issuecomment-7759221946) · [Dados brutos](evidence/local-performance-baseline.json) · [Checkpoint](../rades/local-performance-baseline-state.json)
