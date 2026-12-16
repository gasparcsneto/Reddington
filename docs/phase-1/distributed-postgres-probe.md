# Prova local da fila PostgreSQL

O ensaio executa uma fixture sintética PostgreSQL 17.12, com duas conexões
concorrentes que representam workers, socket Unix privado e autenticação
`peer`. O cluster inicializa com listener TCP desativado. Asserções
verificam `fsync`, `synchronous_commit` e `full_page_writes` ativos.
O banco temporário guarda somente runs, etapas e eventos da fixture.
SQLite continua no runtime do produto.

| Caso | Resultado observado |
| --- | --- |
| Disputa de trabalho | `SKIP LOCKED` permitiu que a segunda conexão recebesse um run diferente enquanto a primeira segurava o lock. |
| Expiração e fencing | A conclusão vencida foi recusada. O segundo worker recebeu epoch 2 e a conclusão tardia do epoch 1 foi recusada. |
| Idempotência | A chave existente preservou o ID e a revisão. A comparação do texto da entrada distinguiu `1.0` de `1`. |
| Eventos e cursor | O cursor por run preservou a visibilidade em commits intercalados. Um segundo escritor do mesmo run recebeu timeout enquanto o primeiro segurava o lock. |
| Reinício | Após parada imediata do PostgreSQL, revisão, checkpoint e eventos confirmados estavam presentes. O evento sem commit foi descartado e o cursor retomou a sequência. |

A expiração foi induzida em um cluster descartável, sem dependência de
espera de relógio. A prova usa locks PostgreSQL reais e o relógio da
persistência, sem credenciais de worker remoto. Backpressure em carga,
latência, recursos, efeitos externos e failover multi-host ficam a cargo
dos ensaios correspondentes. Esta medição avalia propriedades do substrato.
[Contrato](distributed-queue-contract.md)

## Origem e reprodução do ambiente

O ensaio prepara `postgresql-17` e `postgresql-client-17` em um diretório
temporário. A execução usa somente os binários extraídos e um cluster
novo. Os pacotes do sistema e o daemon Docker ficam fora da preparação.

A distribuição observada é Debian trixie amd64. Os dois pacotes são
`17.12-0+deb13u1`. O índice `main/binary-amd64/Packages.xz` foi conferido
com o SHA-256 `be3d7d96a040eda0505c1808cccc67f183bbc05dff0842c50f88e6c396557412`
registrado no `InRelease` assinado. A verificação usou
`sqv --cleartext --keyring /usr/share/keyrings/debian-archive-keyring.gpg`.
[Pré-validação e origem](https://github.com/gasparcsneto/Reddington/pull/145#issuecomment-7759570419)

| Pacote | SHA-256 | Arquivo Debian |
| --- | --- | --- |
| `postgresql-17` | `72443dcedfa0bdfa79dafdf414c18498b89929eeee1555e987c87154f3082fea` | [amd64](https://snapshot.debian.org/file/8744cb6017cc35604d3015c5d4d52437b393d730) |
| `postgresql-client-17` | `53466b127f3f6e95c7a30352db7fcdd7b83d2143a03efbdcd005032b5047aa83` | [amd64](https://snapshot.debian.org/file/7602322b177700f6ee9db6a724b7eadd64cab1ec) |

Verifique os SHA-256 acima antes de executar `dpkg-deb --extract` para
cada arquivo no mesmo diretório isolado. Os binários ficam em
`usr/lib/postgresql/17/bin` dentro desse diretório. Verifique as bibliotecas
com `ldd` e a versão com `postgres --version`. Execute o probe com
`python3 tests/postgres_queue_probe.py --bin-dir <diretório dos binários>`
em um namespace de rede isolado. O script abre um cluster temporário
com `peer` em socket Unix privado e desliga o listener TCP.

[Evidência](evidence/distributed-postgres-probe.json) · [Checkpoint](../rades/distributed-postgres-probe-state.json)
