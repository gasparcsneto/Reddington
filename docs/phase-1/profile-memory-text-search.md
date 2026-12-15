# Busca textual de memória por perfil

**Estado** · Contrato e casos executáveis de referência C41 sobre
`363ce5ec2aaaa9de329683aae50b8d77c72b4c99`. O lote C42 implementou a consulta
Rust. O lote C43 disponibilizou a API autenticada. O SQLite v10 separa as
notas pela chave primária `(profile, key)`, limita cada perfil a 32 notas
e cada nota a 4.096 bytes.
[Implementação do store](profile-memory-text-search-store.md) ·
[API autenticada](profile-memory-text-search-api.md)

## Consulta e resposta

`POST /api/memory-search/{profile}` executa uma consulta somente de leitura
com `Content-Type: application/json`. A rota própria preserva os endereços
de notas existentes, inclusive `/api/memory/alpha/search`. O termo segue
no corpo para ficar fora de URLs. A rota aceita até 4 KiB de corpo e usa
`Cache-Control: no-store` nas respostas, inclusive em erros de consulta.

```json
{"query":"café %_","limit":8,"after":"work"}
```

| Campo | Regra |
| --- | --- |
| `query` | Texto literal com 1 a 256 bytes UTF-8, pelo menos um caractere fora dos espaços ASCII e sem NUL. Busca uma substring na chave ou no valor atual, distingue maiúsculas e minúsculas, preserva espaços e usa a forma Unicode recebida. `%`, `_` e aspas são caracteres literais. |
| `limit` | Inteiro opcional de 1 a 16, com padrão 10. |
| `after` | Chave opcional exclusiva no mesmo formato de IDs das notas, com 1 a 64 caracteres ASCII alfanuméricos, `_` ou `-`. O cliente reutiliza o último cursor com o mesmo perfil e termo. |

Campos desconhecidos e `null` em campos de entrada são erros de forma
com `422`. Valores fora dos limites e IDs inválidos recebem `400`.
Corpos acima do limite recebem `413`. Erros de decodificação usam mensagens
fixas, inclusive quando um nome de campo desconhecido faz parte da entrada.
O termo, o cursor, chaves e valores de notas ficam fora dos erros, logs,
eventos e métricas. Falhas SQL usam as categorias sanitizadas do servidor.
O cliente abre o valor pelo GET
já autorizado e trata `404` se a nota tiver expirado ou sido excluída.

```json
{
  "items": [{"key":"workshop","updated_ms":1800000000000,"expires_ms":1800003600000}],
  "next_after":null
}
```

Cada item contém apenas chave, atualização e prazo quando houver. A
resposta vazia é `200` com `items: []` e `next_after: null`. A consulta
é somente de leitura. O uso de uma nota em um turno exige seleção
explícita pelo caminho de admissão existente.

## Autorização e consistência

Em uma instalação autenticada, o middleware exige login válido e
restringe perfis ao próprio escopo. Um operador ativo pode pesquisar
um perfil explícito, com as mesmas permissões de leitura direta.
`401` corresponde à ausência de login válido no ingresso. `403`
corresponde a escopo proibido, modo legado sem identidade ou revogação
detectada depois do ingresso. A decisão de escopo precede a consulta
SQLite. O handler revalida sessão e perfil após adquirir a conexão e
mantém a barreira de identidade durante a leitura breve. Logout e
substituição de sessão ficam ordenados em relação à consulta. Um logout
posterior não retira uma resposta cuja leitura já foi autorizada.
[Barreira de identidade](../../src/identity.rs) · [Rotas](../../src/main.rs)

Cada página usa uma única instrução de leitura e um instante UTC do
servidor, amostrado imediatamente antes dela. Vale a mesma condição de
GET e de nova admissão, `expires_ms IS NULL OR expires_ms > now_ms`.
O coletor pode estar parado. Notas já vencidas ficam fora inclusive na
igualdade com o relógio. Recibos históricos, backups e memória de outros
perfis ficam fora do conjunto consultado.

A ordenação crescente por `key COLLATE BINARY` é estável dentro da
página. A string vazia é uma fronteira anterior a qualquer ID válido e
serve como parâmetro `after` para a primeira página. O store lê `limit + 1` itens. Se existir
mais um, `next_after` recebe a chave do último item retornado. O cursor
é uma fronteira de ordem e continua válido mesmo após exclusão da sua
chave. Cada nova página observa seu próprio snapshot. Uma inclusão
anterior ao cursor pode ficar para uma nova busca. Edições, exclusões e
vencimentos podem mudar a próxima página.

## Plano de implementação e aceitação

A primeira implementação usa a chave primária existente e `instr` com
parâmetros vinculados. A busca é limitada a um perfil e projeta somente
os metadados. A capacidade atual mantém pequena a leitura do perfil e
dispensa cópia persistente dos valores. O store usa parâmetros vinculados
e relógio injetável. A API aplica limites de corpo, validação e identidade.
O próximo incremento usa o endpoint no Studio para descobrir notas e
abrir valores pelo GET explícito.
Busca semântica e compartilhamento têm contratos futuros próprios.

| Camada | Critério verificável |
| --- | --- |
| Referência SQLite | Testar migração de notas antigas, isolamento, relógio na fronteira, correspondência literal, ordem e cursor após exclusão. Conferir resposta apenas com metadados. |
| Store Rust | Aplicar a consulta a um DB v10, testar reabertura, coluna de prazo ausente, relógio determinístico, consulta em paralelo com escrita, limite e seleção de perfil. |
| API em loopback | Exercitar dono, vizinho, operador, sem login, login revogado e modo legado. Verificar limites, não ecoar entrada, `no-store`, retorno vazio e GET de uma chave chamada `search`. |
| Studio | Exibir somente as chaves e metadados retornados. Limpar resultados na troca de perfil ou termo, descartar respostas obsoletas e testar seleção e paginação por teclado em desktop e smartphone. |

[Casos de referência](../../tests/test_memory_text_search_contract.py) ·
[ADR](../decisions/0010-profile-memory-text-search.md)

## Evidência do lote

No HTTP da base, uma nota chamada `search` completou gravação, leitura e
exclusão, e a leitura por outro perfil recebeu `403`. Na base do C41 a
rota proposta retornou `404`. No SQLite 3.53.1 de referência, os seis
casos passaram. `EXPLAIN QUERY PLAN` selecionou o índice da chave primária
pelos limites de perfil e chave. O relatório do store contém a medição
de latência da consulta integrada.
[Resultados e plano observado](evidence/profile-memory-text-search-contract.json)
