# API de tratamento de falhas por revisão

O operador gerencia o vínculo de uma publicação local no caminho
`/api/workflows/{id}/revisions/{revision}/failure-handler`. A API exige
uma sessão de operador. As respostas usam `Cache-Control: no-store`.

| Operação | Contrato |
|---|---|
| `GET` no caminho do vínculo | Retorna origem, destino, geração e habilitação. Retorna JSON `null` quando a publicação é elegível e ainda está sem vínculo. |
| `PUT` com `command: bind` | Fixa a revisão de destino na geração esperada. A primeira configuração usa a geração zero. |
| `PUT` com `command: revoke` | Revoga o vínculo na geração esperada e desarma as entregas pendentes. Os handlers já admitidos permanecem no histórico. |
| `GET` em `/events` abaixo do vínculo | Retorna gerações em ordem crescente, com operador, horário, destino e estado. O cursor `next_after` delimita a próxima página. |

Um conflito de configuração retorna HTTP 409. A atualização valida a
sessão durante a transação e antes do commit. A auditoria acompanha a
mesma transação. Uma requisição que perdeu a confirmação pode consultar
a geração atual antes de decidir se repete a operação.

Exemplo de configuração de uma publicação que ainda não tem vínculo.

```json
{
  "expected_generation": 0,
  "change": {"command": "bind", "target": {"id": "local-handler", "revision": 1}}
}
```

A revogação usa `{"expected_generation":1,"change":{"command":"revoke"}}`.
O histórico de configuração aceita `after` e `limit`, de 1 a 50 itens
por página. A auditoria de execução usa o histórico normal de eventos.
O detalhe da origem expõe `failure_delivery`. O detalhe do handler
expõe `failure_source`. Os eventos de origem identificam o handler
admitido e a API bloqueia seu replay direto e a associação de efeitos
externos.

O ensaio HTTP usa um worker independente, duas atualizações
concorrentes, uma falha determinística de transformação e reinício
de servidor e worker. A confirmação da revogação desarmou uma entrega
pendente antes da admissão. O sink local controlado recebeu zero efeitos
originados do handler.
[Motor e garantias](workflow-failure-handler-engine.md) ·
[Evidência](evidence/workflow-failure-handler-api.json)
