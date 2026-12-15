# Retenção de memória no SQLite

O schema v10 adiciona `profile_memory.expires_ms` como campo
anulável e inclui um índice parcial por prazo, perfil e chave.
A migração roda na mesma transação de inicialização e preserva as
notas e os recibos das versões anteriores.
[Migração](../../src/sqlite.rs)

`remember_with_retention` valida o prazo no relógio obtido após
`BEGIN IMMEDIATE`. A transação descarta notas vencidas do perfil,
preserva o prazo anterior quando a política está ausente e aplica a
quota às notas vigentes. O mesmo filtro de vigência atende a leitura
direta, a exclusão e a admissão dos dois tipos de turno. O store
expõe `prune_expired_memory`, que recolhe até 128 notas por execução,
ordenadas por prazo, perfil e chave. Uma renovação confirmada antes
da coleta preserva a nota.

Um turno determinístico com uma nota expirável conserva
`reply.recalled_source` e deixa `reply.recalled` nulo. O turno local
com modelo conserva prazo e origem no recibo e entrega o instantâneo
privado ao supervisor. Uma tentativa já admitida mantém seu
instantâneo enquanto o trabalho está em curso. A reutilização da
chave de turno devolve o recibo anterior. Na admissão de um novo
turno com modelo, a referência expirada retorna `404` antes de criar
uma tentativa.
[Contrato](profile-memory-retention.md) · [Store de turnos](../../src/model_turns.rs)

## Evidências

- `cargo test --locked --test durable memory_retention` cobre migração
  v9 com histórico, fronteira do prazo e repetição de escrita, quota por
  perfil, disputa entre escritores, coleta limitada, replay e admissão
  antes e depois da expiração.
  [Testes Rust](../../tests/durable/memory_retention.rs)
- O ensaio HTTP usou o servidor normal e uma nota sintética em um
  banco temporário. A preparação gravou o prazo por SQL para verificar
  a fronteira das rotas existentes. O GET ativo retornou a expiração.
  Depois do vencimento, GET e DELETE retornaram `404`. O valor da nota
  ficou fora do recibo persistido, e o replay manteve a proveniência
  depois de reiniciar o servidor.
  [Ensaio HTTP](evidence/profile-memory-retention-store.json)

O próximo lote expõe a política no PUT autenticado e liga a coleta
periódica ao processo HTTP. A qualificação Hermes em cgroup delegado
continua como dependência da rota Hermes por perfil.
