# Autoridade PostgreSQL no laboratório local

A [matriz de operações](../decisions/0032-optional-postgres-queue-adapter.md#autoridade-do-laboratório-local)
define permissões por papel. A prova usa PostgreSQL 17.12 temporário, sem
listener TCP, com autenticação peer em socket Unix. O laboratório mapeia
o UID de teste para papéis distintos e verifica a identidade efetiva de
cada nova conexão.

```sh
python3 tests/postgres_pure_admission_smoke.py --contract authority --bin-dir /path/to/postgresql/17/bin
```

O papel de migração cria e possui o schema. O coordenador publica,
admite e cancela workflows puros. O worker restrito consulta runs e
estatísticas. O PostgreSQL retorna `42501` quando o papel restrito
tenta publicar, cancelar, adquirir ou concluir um lease, assumir outro papel
ou fazer DDL. O teste inspeciona propriedade, privilégios de `PUBLIC`,
acesso entre schemas e uma tabela homônima em um schema gravável.
Em uma configuração de socket inválida, a entrada opt-in retorna
erro sanitizado sem incluir valores sensíveis de configuração.

A fronteira de identidade do lease permanece aberta. O port compara
o identificador de worker presente no lease com o dado apresentado
pelo chamador autorizado. Vincular o lease ao principal autenticado
é condição para habilitar mutações por workers com papéis próprios.
A composição HTTP e os ambientes de perfis continuam SQLite.

[Evidência](evidence/distributed-postgres-local-authority-contract.json) ·
[Checkpoint](../rades/distributed-postgres-local-authority-contract-state.json)
