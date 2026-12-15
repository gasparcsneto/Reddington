# API privada de busca semântica

`POST /api/memory-semantic-search/{profile}` aceita um JSON de até
4 KiB com `query` de 1 a 256 bytes UTF-8 e `limit` de 1 a 16
(padrão 10). A rota exige login do próprio perfil. Ela valida a sessão
antes de selecionar o modelo e depois de obter o vetor. O logout e a
substituição do login interrompem a consulta pendente. A leitura final
revalida a geração, a revisão e os prazos no SQLite.
[Rota e indexação](../../src/memory_semantic_api.rs)

A resposta com `Cache-Control: no-store` contém `index_state` e
`items`. Cada item tem chave, instante de atualização e vencimento
quando definido. `ready` indica que as notas vigentes do perfil foram
representadas. `indexing` indica cobertura parcial, inclusive para
notas recusadas por limite de tokens. A consulta literal continua
disponível pela rota de busca textual.
[Contrato e limites](profile-memory-semantic-search.md)

| HTTP | Condição |
| --- | --- |
| 401 | Sessão ausente, encerrada ou substituída |
| 403 | Outro perfil, conta operadora ou modo sem autenticação |
| 409 | Geração do índice alterada durante a consulta |
| 429 | Vaga de embeddings ocupada |
| 503 | Busca semântica indisponível para o perfil ou falha do provedor |
| 504 | Prazo do supervisor excedido |

Respostas de validação preservam os status de forma e limite do
extrator HTTP e usam mensagens fixas. Consulta, texto das notas, vetores,
escores e tokens do provedor ficam fora do corpo de resposta.

## Ativação

Configure a autenticação local e as três opções abaixo para a instância
HTTP. A lista só aceita perfis cadastrados. A inicialização verifica o
modelo antes de ativar a lista, e o servidor agenda as revisões
pendentes entre solicitações de busca com uma vaga compartilhada.
O modo de worker de workflows não precisa dessas opções. Remover um
perfil da lista, ou iniciar sem as três opções, descarta a configuração e
os derivados daquele perfil. As notas permanecem disponíveis.

```sh
export REDDINGTON_AUTH_FILE=/caminho/authority.json
export REDDINGTON_MEMORY_EMBEDDING_ARCHIVE=/caminho/llama-b7966-bin-ubuntu-x64.tar.gz
export REDDINGTON_MEMORY_EMBEDDING_GGUF=/caminho/Qwen3-Embedding-0.6B-Q8_0.gguf
export REDDINGTON_MEMORY_EMBEDDING_PROFILES=meu-perfil
cargo run --locked
```

Arquivos ou isolamento indisponíveis deixam a busca semântica com
resposta 503 e permitem trabalhar com as notas e a busca textual.
Uma nova inicialização verifica os artefatos corrigidos.
[Artefatos fixados e isolamento](profile-memory-embedding-runtime.md)

## Validação

O smoke padrão usa apenas loopback e verifica perfis, modo legado,
validação estrita do corpo, estado desabilitado e cabeçalhos. O ensaio
opcional usa o Qwen real, inclui disputa de vaga, timeout controlado,
recuperação, revogação durante a inferência e conflito de geração.
O próximo lote apresenta as duas formas de busca no Studio com seleção
explícita e descarte de respostas antigas.
[Teste](../../tests/memory_semantic_api_smoke.py) ·
[Evidência](evidence/profile-memory-semantic-api.json) ·
[Checkpoint](../rades/profile-memory-semantic-api-state.json)
