# Despacho autenticado de delegações

A Continuidade 059 liga a fila SQLite v15 às sessões autenticadas e ao
catálogo fixo de ferramentas puras. A aprovação referencia um turno
local concluído pelo mesmo login. O resultado é publicado depois de
revalidar a autorização e a geração da reserva.
[Rotas e dispatcher](../../src/delegation_api.rs) · [Contrato](profile-agent-delegation-contract.md)

## Configuração e API

O operador concede o despacho informando os perfis cadastrados em
`REDDINGTON_DELEGATION_PROFILES`. A lista é vazia por padrão. O perfil
precisa de um turno local concluído sob a mesma sessão para aprovar
uma tarefa. A configuração do modelo local continua independente.
[Configuração de inferência](profile-inference-contract.md)

```sh
export REDDINGTON_DELEGATION_PROFILES=meu-perfil
```

| Método e rota | Resultado |
| --- | --- |
| `GET /api/agents/{profile}/delegation-tools` | Catálogo fechado com `math.sum`, `text.uppercase`, schemas e SHA-256 dos manifestos. |
| `POST …/model-turns/{parent}/delegations` | Aprovação explícita de até 16 KiB. Retorna `202` para uma tarefa nova e `200` para uma repetição equivalente. |
| `GET …/delegations/{id}` | Recibo com estado, prazo e resultado quando disponível para o login de origem. |
| `POST …/delegations/{id}/cancel` | Cancela uma tarefa ativa ou devolve o estado terminal. |
| `GET …/delegations/{id}/events` | Eventos com sequência, tipo, tentativa e horário. |

O catálogo e os recibos exigem login do próprio perfil habilitado.
A aprovação lê apenas campos conhecidos e compara o manifesto que
identifica a ferramenta e o schema escolhidos. Uma conta distinta no
mesmo perfil recebe `404` ao tentar usar o turno ou recibo alheio.
O operador e perfis fora do escopo recebem `403`. O middleware exige
sessão válida e responde com `Cache-Control: no-store`.

## Execução e revogação

O dispatcher consulta a fila em intervalos de 150 ms. Ele reserva uma
tarefa sob a autoridade de sessão, revalida a reserva e chama o registro
local de ferramentas. O cálculo ocorre fora dos locks de banco e
identidade, com argumentos limitados a texto curto ou até 128 inteiros
assinados. A execução fica restrita às duas funções Rust do catálogo
fixado. O dispatcher recebe apenas o argumento aprovado. O modelo
que produziu o turno pai não recebe um novo pedido.

Ao gravar, o dispatcher verifica novamente a lista de logins ativos, o
manifesto, a geração e os prazos do store. Logout ou substituição do
login cancelam a reserva ainda em andamento. Uma publicação só
acontece se a reserva continuar vigente. O teste de concorrência
substitui o login durante a chamada de execução e verifica o estado
cancelado e a ausência do resultado.

Uma trava consultiva por arquivo SQLite canônico protege a autoridade
de sessões contra uma segunda instância HTTP com delegação habilitada.
Ela é mantida durante o despacho. Ao assumir a propriedade após reinício,
o servidor interrompe os trabalhos das sessões anteriores e purga os
payloads. O modo de worker de workflows continua independente.

## Evidência

O smoke em loopback usa uma fixture SSE para concluir o turno pai e
executa as duas funções puras reais. Cobre perfil vizinho, conta no
mesmo perfil, catálogo, tamanho do corpo, confirmação explícita,
deduplicação, eventos, cancelamento terminal, limite por turno,
troca de login e bloqueio de uma segunda instância. O próximo lote
exibe a revisão do argumento e o acompanhamento da tarefa no Studio.
[Teste HTTP](../../tests/delegation_api_smoke.py) ·
[Evidência](evidence/profile-agent-delegation-dispatch.json) ·
[Checkpoint](../rades/profile-agent-delegation-dispatch-state.json)
