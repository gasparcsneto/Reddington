# F1-MCP-PURE-CALL · Chamada pura em fixture local

O CLI `integrations.mcp_pure` executa uma chamada por rodada ao peer
determinístico distribuído com o projeto. O operador seleciona explicitamente
`fixture.text_preview` e fornece um arquivo local de argumentos. O CLI
sempre usa o mesmo executável de teste e monta somente os dois módulos
necessários em leitura, com Bubblewrap, rede isolada e diretório temporário.
A ferramenta retorna o prefixo Unicode solicitado e indica se houve truncamento.

O cliente fixa MCP `2025-11-25` e o SHA-256 do par de esquemas dessa fixture.
Ele valida o objeto de argumentos antes de enviar qualquer mensagem RPC.
O campo `text` tem de 1 a 1.024 pontos de código e `limit` deve ser inteiro
entre 1 e 80. O arquivo tem limite de 16 KiB. O cliente confirma o esquema
no `tools/list` e só então envia `tools/call` ao mesmo processo. A descoberta
e a chamada compartilham um prazo total de cinco segundos. Um erro de
protocolo ou timeout encerra a rodada. Em sucesso, só a resposta estruturada
validada entra na saída. Conteúdo textual, anotações e mensagens de erro
enviados pelo peer não são repassados.

A permissão do catálogo de descoberta continua restrita a leitura. A
invocação da fixture é um caminho separado, acionado localmente pelo
operador. O Studio e a API continuam limitados a exibir o catálogo verificado.
A próxima etapa é desenhar o recibo e a aprovação explícita do operador para
a chamada pura, vinculando o esquema e os argumentos.

## Reprodução

```sh
python3 -m unittest discover -s tests -p test_mcp_pure.py -v
python3 -m integrations.mcp_pure \
  --tool fixture.text_preview \
  --arguments tests/fixtures/mcp-pure-args.json
```

Na execução com Bubblewrap, a entrada sintética `áβ💡ok` e o limite 3
produziram `áβ💡` e `truncated: true`. Os testes também verificam chamada
única, prazo compartilhado, rejeição de argumentos inválidos e campos
duplicados, mudança de esquema antes da chamada, erro do peer, saída
malformada e timeout sem nova tentativa.

[Evidência da chamada isolada](evidence/mcp-pure-call.json) ·
[Testes da fixture](../../tests/test_mcp_pure.py) ·
[Especificação de ferramentas MCP](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)
