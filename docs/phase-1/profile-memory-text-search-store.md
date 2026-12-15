# Busca textual no store SQLite

`SqliteStore::search_memory` recebe perfil, termo, tamanho de página,
cursor e relógio injetável. O método valida perfil e cursor com a gramática
de chaves existente, limita a consulta a 256 bytes e retorna até 16 itens.
A conexão prepara uma instrução com parâmetros vinculados. Depois de
amostrar o relógio, aplica `expires_ms IS NULL OR expires_ms > now_ms`
e procura o termo literal com `instr` na chave ou no valor. A página
projeta somente chave, data de atualização e prazo. O item adicional
determina se a chave do último item entregue será o próximo cursor.
[Consulta Rust](../../src/sqlite.rs) · [Contrato](profile-memory-text-search.md)

A operação consulta o esquema v10 pela chave composta existente. O
chamador é responsável por confirmar identidade e escopo antes de passar
o perfil autorizado. O próximo lote liga o endpoint autenticado e valida
permissão, sessão vigente, limites HTTP e respostas sanitizadas.
[Estado de retomada](../rades/profile-memory-text-search-store-state.json)

## Verificação

Os testes Rust cobrem a busca em notas herdadas de um banco v9 migrado,
a exclusão no limite exato do relógio mesmo sem coleta, busca literal
Unicode, escopo do perfil, ordem binária e cursor removido. Duas conexões
SQLite independentes verificam a leitura da versão confirmada enquanto
uma atualização está aberta e da versão nova após a confirmação da escrita.
[Casos do store](../../tests/durable/memory_search.rs) ·
[Caso de migração](../../tests/durable/memory_retention.rs)

## Medição local

O ensaio opcional usa um banco temporário em disco, um perfil com 32 notas
de 4.096 bytes, conexão reutilizada, cache aquecido, página de dez itens
e nenhuma escrita concorrente. Faz 100 consultas de aquecimento e 1.000 de
medição por cenário. Um termo não ocorre na memória. O outro ocorre
no fim da última nota. Os percentis descrevem o tempo de parede de uma
chamada ao store, incluindo preparação em cache, relógio injetado,
consulta e materialização. O escopo da medição é a chamada direta Rust.

```bash
cargo test --locked --test durable search_store_latency -- --ignored --nocapture
cargo test --locked --release --test durable search_store_latency -- --ignored --nocapture
```

[Resultados e ambiente](evidence/profile-memory-text-search-store.json)
