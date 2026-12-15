# Portabilidade de publicações na API Rust

O SQLite v27 registra o recibo da importação na mesma transação
que grava as publicações. Cada publicação do pacote recebe um ID
novo e começa na revisão 1. As chamadas são remapeadas para os IDs
correspondentes às revisões de origem. O servidor revalida o IR
puro e as referências antes de gravar.
[Contrato do formato](workflow-portability-contract.md) ·
[ADR 0025](../decisions/0025-portable-workflow-bundles.md)

## API de operador

As rotas exigem uma sessão autenticada de operador. Os corpos de
prévia e confirmação recebem os mesmos bytes do arquivo JSON, com
limite de 2 MiB. O servidor valida formato, referências, limites,
chaves únicas e os SHA-256 de cada publicação.

| Operação | Rota | Resultado |
|---|---|---|
| Exportar | `GET /api/workflows/{id}/revisions/{revision}/bundle` | `200` com o pacote UTF-8 |
| Conferir | `POST /api/workflow-bundles/{namespace}/preview` | `200` com `sha256`, `confirmation`, `root_id` e o mapa de publicações |
| Confirmar | `POST /api/workflow-bundles/{namespace}/import` | `201` na primeira gravação e `200` com `reused: true` na repetição |

A confirmação envia `If-Match: "<confirmation>"` com o valor exato
da prévia. O token deriva do formato, do namespace e do SHA-256 do
arquivo. Mesmo uma alteração de espaço em branco exige nova
prévia. O servidor responde com `409` se o arquivo ou o destino
mudaram, ou se o namespace colide com uma publicação existente.
A confirmação cria publicações disponíveis para a execução
manual. Registros de gatilhos, conexões e credenciais continuam
sujeitos às suas próprias operações autenticadas.

## Validação do candidato

Seis casos Rust cobrem exportação determinística, tokens numéricos,
duas revisões do mesmo filho, dados inválidos, mudança após prévia,
colisão, rollback, reabertura, concorrência e migração v26.
O teste HTTP em rede local isolada valida a sessão de ator,
o limite da rota, a prévia sem escrita, a confirmação explícita e
o recibo após reinício. O workflow importado executa a filha fixada
e retorna o valor `314` e o valor de ponto flutuante `1.0` após
a origem avançar de revisão. A aceitação visual está agendada em
`F1-WORKFLOW-PORTABILITY-STUDIO`.
[Evidência](evidence/workflow-portability-engine.json)
