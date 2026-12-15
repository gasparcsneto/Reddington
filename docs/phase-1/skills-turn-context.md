# F1-SKILLS-TURN-CONTEXT · Uma skill no turno local

O turno determinístico aceita opcionalmente uma skill concedida ao
perfil autenticado. A seleção é explícita e usa a referência e a
geração devolvidas pelo catálogo de skills do perfil.
[Catálogo e identidade](skills-api.md)

Em `POST /api/agents/{profile}/{session}/turns`, inclua `skill`
com a seguinte forma junto de `request_key` e `input`:

```json
{
  "skill": {
    "reference": {
      "skill_id": "outline-notes",
      "revision": 1,
      "package_sha256": "64b6402ee19e48faa0d8127e96f70b3f5a18127e0cbee9b8e5498455bf004304"
    },
    "generation": 1
  }
}
```

O handler obtém o perfil da sessão local. A barreira de identidade
serializa a admissão com logout e troca de login. O estado da sessão
é conferido após a entrada na transação imediata SQLite. A transação
valida referência e geração, carrega o texto se o turno for novo e
grava o resultado. A skill chega ao provedor em um campo próprio de
`TurnContext`, marcado como `untrusted_skill_text`. O input do turno e
a seleção explícita de ferramentas seguem seus contratos anteriores.
Texto da skill que sugere chamadas fica no anexo de dados. Uma operação
de ferramenta depende de seleção explícita e do catálogo local.

O provedor de produção desse caminho é determinístico e local.
O teste do store verifica os bytes literais recebidos pelo provedor,
a marca de confiança e a identificação do perfil. O recibo e o
histórico mostram referência e geração da skill. A gravação usa o
campo `request` do esquema SQLite v8 para a seleção. O texto fica no
registro de skills, e o resultado desse provedor contém apenas sua
resposta ao turno, memória recuperada e resultado da ferramenta
explicitamente pedida.

## Replay e compatibilidade

O perfil precisa de uma concessão vigente para repetir um pedido
com skill, mesmo quando existe um recibo para a chave. Um replay
autorizado devolve o mesmo recibo, com zero novas chamadas ao
provedor e à ferramenta. Revogar e conceder de novo altera a geração.
Um pedido com a geração antiga recebe `403`. A nova geração requer
uma nova chave de turno quando a chave anterior já registrou a
seleção antiga. O histórico do perfil conserva a proveniência do que
já foi executado.

Omitir `skill` ou enviar `null` preserva a representação canônica
dos turnos anteriores. O teste abre um registro persistido no formato
v8, repete o pedido e verifica o mesmo id e horário sem nova execução.
A integração HTTP também testa turno simples em modo legado e recusa
da seleção de skill nesse modo.

## Evidência

| Ensaio | Resultado verificado |
|---|---|
| Contexto do provedor | Anexo com bytes, digest, perfil e marca de confiança corretos. Nenhuma ferramenta selecionada por conteúdo da skill. |
| Permissões | Acesso cruzado, operador sem escopo de perfil, sessão encerrada e geração obsoleta recebem recusa. Ferramenta local registrada funciona mediante seleção explícita. |
| Replay | A mesma chave e seleção autorizada retornam o recibo salvo. Revogação após reconcessão invalida a seleção anterior. Reusar a chave com geração diferente produz conflito. |
| Persistência | Histórico conserva referência e geração. O texto literal fica no store de skills, e o replay de um registro v8 simples mantém sua representação. |

Execute `cargo test --locked --test durable skills::` e
`python3 tests/skills_turn_smoke.py` após compilar o binário.
O ensaio HTTP usa contas sintéticas e servidor local. O provedor
determinístico informa consumo de tokens indisponível.
[Testes do store](../../tests/durable/skills.rs) ·
[Ensaio HTTP](../../tests/skills_turn_smoke.py)

## Retomada

`F1-STUDIO-SKILL-TURN` integra catálogo e seleção de skill ao turno
no Studio. A aceitação inclui perfil autenticado, apresentação literal
da revisão escolhida, proveniência no resultado, recusa após revogação
e navegação por teclado em desktop e viewport de smartphone.
