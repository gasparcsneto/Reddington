# API autenticada de retenção de execuções

O operador configura a retenção por workflow. A política começa
desativada. A prévia apresenta um lote de até 16 candidatas e o
servidor exige uma confirmação explícita. Os limites, vínculos e
cortes seguem o contrato de retenção.
[Contrato](workflow-run-retention-contract.md) ·
[Store v28](workflow-run-retention-store.md)

| Operação | Rota | Resultado |
|---|---|---|
| Consultar política | `GET /api/workflows/{id}/retention` | Revisão e idade configurada |
| Configurar | `PUT /api/workflows/{id}/retention` | Próxima revisão da política |
| Emitir prévia | `POST /api/workflows/{id}/retention/preview` | Plano, digest e cursor |
| Aplicar | `POST /api/workflows/{id}/retention/apply` | `201` com o recibo ou `200` para o mesmo operador que reapresenta a confirmação |

Na configuração, envie `expected_revision` e uma regra
`retention` com modo `disabled` ou modo `after` e `age_ms`.
Para a primeira prévia, envie um objeto vazio. O campo opcional
`after` recebe o cursor da página anterior. A aplicação recebe
o objeto `plan` emitido pela prévia e o digest retornado em
`If-Match: "<confirmation>"`.

## Fronteira de confirmação

O SQLite v29 registra o digest de uma prévia emitida para um
operador, um workflow e uma sessão. A referência da sessão no
SQLite é derivada do escopo aleatório de aprovação. O registro
tem prazo de cinco minutos e a próxima prévia no mesmo escopo de
operador e workflow substitui a anterior. O registro permite
128 prévias pendentes no total. Uma página vazia encerra a
revisão anterior e fica sem confirmação aplicável.

O servidor confere a sessão autorizada até o commit. Dentro da
transação, a aplicação exige o registro da prévia e verifica
o digest, a política e os vínculos atuais. O SHA-256 identifica o plano. O registro da sessão comprova
a emissão da prévia pelo servidor. Uma vez confirmado, o
recibo pertence ao operador e continua idempotente após o
reinício com nova sessão.
[Orientação de supervisão](https://github.com/gasparcsneto/Reddington/pull/105#issuecomment-7753313923)

O produto compacta detalhes logicamente no store local mediante
confirmação. A operação conserva o ID e o estado terminal. As
rotas de detalhes, eventos e replay retornam `410 Gone` para a
execução compactada. O tamanho físico do SQLite, os arquivos WAL
e o prazo de retenção de backups seguem sua própria operação.

## Aceitação

Os testes Rust verificam prazo, capacidade limitada, migração
v28 e recibo preservado. O teste HTTP usa processos locais e
comprova acesso de operador, escopo e rotação de sessão, revisão
desatualizada, rejeição de plano fabricado e as corridas com replay,
efeito e revogação. O efeito de teste fica sujeito à aprovação
e o receptor permanece sem chamadas. A interface de operador
será disponibilizada no próximo incremento.
[Evidência](evidence/workflow-run-retention-api.json)
