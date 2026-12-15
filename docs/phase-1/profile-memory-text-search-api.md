# Busca textual na API autenticada

`POST /api/memory-search/{profile}` recebe o termo literal no corpo JSON,
um limite opcional de 1 a 16 com padrão 10 e o cursor exclusivo `after`.
A resposta contém chaves, datas de atualização, prazos opcionais e
`next_after`. O cliente recupera o valor pelo `GET /api/memory/{profile}/{key}`.
A rota de consulta usa `Cache-Control: no-store` e limita o corpo a
4.096 bytes. O caminho direto aceita chaves como `search`.
[Contrato completo](profile-memory-text-search.md) · [Store SQLite](profile-memory-text-search-store.md)

O middleware verifica o login no ingresso e limita os perfis ao próprio
escopo. Um operador autenticado escolhe o perfil explicitamente. A
consulta usa a mesma barreira de identidade da gravação de política de
retenção. O handler adquire o store, revalida a sessão e o perfil e
mantém a barreira ativa durante a leitura. O relógio e a vigência da
sessão são avaliados junto à consulta. A resposta de erro da decodificação
usa campos fixos, inclusive quando o JSON contém uma chave desconhecida.
[Rota e decodificação](../../src/main.rs) · [Barreira](../../src/identity.rs)

| Caso | Resposta |
| --- | --- |
| Login ausente, substituído ou encerrado antes do ingresso | `401` |
| Perfil alheio, modo legado ou revogação após ingresso | `403` |
| Sintaxe JSON ou valores inválidos | `400` |
| Corpo acima de 4.096 bytes | `413` |
| Tipo de conteúdo incompatível | `415` |
| Forma inválida, campos repetidos, desconhecidos ou nulos | `422` |
| Página sem notas vigentes correspondentes | `200` com `items: []` e `next_after: null` |

## Verificação

Após `cargo build --locked`, execute `python3 tests/memory_text_search_api_smoke.py`.
O ensaio usa o binário real, SQLite temporário, loopback e contas sintéticas.
Verifica a visibilidade da nota expirada ainda presente no banco, o cursor,
o limite padrão, a compatibilidade da chave `search`, o logout e a fronteira
de 4.096 bytes. O teste Rust de identidade verifica a recusa de um acesso
capturado quando a sessão é substituída ou encerrada. O ensaio HTTP integra
a CI de pull request.
[Ensaio](../../tests/memory_text_search_api_smoke.py) ·
[Evidências](evidence/profile-memory-text-search-api.json) ·
[Checkpoint](../rades/profile-memory-text-search-api-state.json)
