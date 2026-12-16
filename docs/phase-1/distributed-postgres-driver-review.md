# Revisão dos drivers PostgreSQL para o adaptador experimental

A avaliação usa manifests descartáveis derivados do build atual. As três
resoluções conservaram Tokio 1.48.0 e compilaram ou passaram em `cargo check`
com Rust 1.92.0. Os grafos abaixo contam dependências normais e de build em
Linux x86_64, com versões adicionais em relação ao lock atual do produto.
O `Cargo.toml` e o `Cargo.lock` do produto mantêm o SQLite como padrão.
[Inventário, checksums e comandos](evidence/distributed-postgres-driver-review.json)

| Opção | Versão | Pares pacote/versão adicionais | Modelo de uso |
| --- | --- | ---: | --- |
| `postgres` | 0.19.15 | 41 | API síncrona que dirige o `tokio-postgres` num runtime próprio. Encaixa nos ports síncronos quando chamada no pool bloqueante com capacidade limitada. |
| `tokio-postgres` | 0.7.19 | 40 | API assíncrona. O chamador dirige a conexão e coordena o encerramento e a capacidade. A integração assíncrona integral exigiria rever os ports. |
| `sqlx` | 0.8.6 | 84 | API assíncrona com pool integrado. A variante examinada habilitou `postgres` e `runtime-tokio`. O pool oferece limites de conexões e timeout de aquisição. |

Os três pacotes de entrada oferecem MIT ou Apache-2.0, com arquivos de
licença nos tarballs conferidos por SHA-256. A triagem também conferiu os
avisos empacotados de 22 dependências com variantes Unicode ou metadata
legada. A distribuição do recurso opcional precisa conservar os avisos
aplicáveis, incluindo os da base Unicode. O OSV devolveu zero alertas para os
111 pares adicionais consultados na data da revisão. Esse resultado cobre
as versões e o grafo Linux registrados. Uma revisão para distribuição
precisa recolher evidências do lock e das plataformas efetivamente usadas.
[Licenças e consulta de advisories](evidence/distributed-postgres-driver-review.json)

## Prova local da opção síncrona

O binário de teste usou `postgres` em `tokio::task::spawn_blocking` e abriu
um PostgreSQL 17.12 descartável por socket Unix privado com autenticação
`peer`. A configuração efetiva tinha listener TCP desativado. O servidor
aplicou `statement_timeout` de 150 ms e `lock_timeout` de 100 ms. O primeiro
cancelou uma consulta sintética com SQLSTATE `57014`. O segundo recusou uma
escrita que disputava lock com SQLSTATE `55P03`. O valor persistido ficou
intacto após o timeout, e a mesma sessão aceitou a escrita depois da
liberação do lock. As durações brutas descrevem uma execução dessa prova.
[Amostra da prova](evidence/distributed-postgres-driver-review.json)

A biblioteca expõe cancelamento por token e configurações de TLS. A prova
usou os timeouts do servidor por socket Unix e o resultado local cobre
somente esse caminho. Uma futura operação TCP exige transporte autenticado,
política de TLS, prazos explícitos de operação e ensaio de perda de conexão.
O driver síncrono é o primeiro candidato experimental para publicação e
admissão puras com os ports atuais. O próximo recorte precisa validar schema,
autoridade de revisão, atomicidade e deduplicação sob concorrência.
[ADR 0032](../decisions/0032-optional-postgres-queue-adapter.md)

## Reprodução

A partir da raiz do checkout, crie um manifesto descartável com a mesma
lista de dependências do produto, acrescentando o driver fixado. O lock da
fixture preserva a resolução usada no build de teste.

```sh
reddington_driver_trial=$(mktemp -d)
mkdir "$reddington_driver_trial/src"
cp Cargo.toml "$reddington_driver_trial/Cargo.toml"
printf '\npostgres = { version = "=0.19.15", default-features = false }\n' >> "$reddington_driver_trial/Cargo.toml"
cp tests/fixtures/postgres_driver_probe.Cargo.lock "$reddington_driver_trial/Cargo.lock"
cp tests/fixtures/postgres_driver_probe.rs "$reddington_driver_trial/src/main.rs"
cargo build --locked --manifest-path "$reddington_driver_trial/Cargo.toml"
python3 tests/postgres_driver_probe.py --bin-dir "$reddington_postgres_bin" \
  --driver-binary "$reddington_driver_trial/target/debug/reddington"
```

Use em `reddington_postgres_bin` o diretório dos binários PostgreSQL
verificados. A execução do teste ocorreu em namespace de rede isolado.
[Proveniência Debian](https://github.com/gasparcsneto/Reddington/pull/145#issuecomment-7759570419) ·
[Checkpoint](../rades/distributed-postgres-driver-review-state.json)
