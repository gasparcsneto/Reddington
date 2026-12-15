# F1-TOOL-MCP · Descoberta local de ferramentas

O cliente local usa JSON-RPC 2.0 sobre stdio e exige a negociação da versão
MCP `2025-11-25` com a capacidade `tools`. Ele envia `initialize`,
`notifications/initialized` e `tools/list`. Uma solicitação `ping` do
servidor recebe resposta. Outras solicitações e notificações do servidor
interrompem a descoberta. O cliente não solicita `tools/call`, recursos,
prompts ou amostragem. O catálogo fica fora da API e do Studio neste lote.

O operador escolhe um executável local, um manifesto v1 revisado e as
permissões `--allow` para a rodada. O cliente aceita somente a interseção entre
essa lista, o manifesto e o catálogo recebido. Cada entrada aceita precisa
ter o mesmo SHA-256 dos esquemas de entrada e saída do manifesto. O hash cobre
o JSON do par `inputSchema` e `outputSchema`, com chaves ordenadas,
separadores compactos e escapes ASCII. A saída registra nomes, protocolo,
hashes e a permissão exclusiva de catálogo. Descrições e anotações do servidor
não são publicadas. Um esquema alterado, uma versão incompatível ou uma
declaração duplicada invalida a descoberta inteira. O hash vincula os esquemas
à revisão humana. O comportamento do executável e seus efeitos precisam de
validação própria antes de habilitar chamada.

O cliente compartilha o transporte já usado pelo ACP. O CLI exige Bubblewrap
e inicia o peer com namespaces isolados, ambiente reduzido, diretório
temporário privado e arquivos de runtime explicitamente montados em leitura.
A descoberta tem prazo de cinco segundos, quadros de até 64 KiB, oito páginas
e 128 declarações. Encerrar o transporte fecha a entrada e pode sinalizar o
processo caso não saia. O CLI não recebe caminhos ou executáveis via HTTP.

## Reprodução

```sh
python3 -m unittest discover -s tests -p test_mcp_discovery.py
python3 -m integrations.mcp --manifest tests/fixtures/mcp-catalog.json \
  --allow text.preview --runtime "$PWD/tests/mcp_catalog_peer.py" \
  -- /usr/bin/python3 "$PWD/tests/mcp_catalog_peer.py"
```

A fixture declara três ferramentas em duas páginas. `text.preview` consta no
manifesto e foi autorizada. `text.hidden` consta no manifesto e ficou sem
permissão nessa rodada. `text.unlisted` não consta no manifesto. Somente a
primeira apareceu na saída. Foi repetido o ensaio de isolamento do transporte
compartilhado com o ACP.

A interoperabilidade foi testada também com um peer do SDK oficial Python
`mcp 2.3.0`, negociando a versão fixada apesar de o SDK suportar versões
posteriores. Para reproduzir, use o runner opcional `tests/mcp_sdk_smoke.py`
com `--python /caminho/venv/bin/python` e argumentos `--runtime` para as
pastas necessárias desse ambiente de teste e do interpretador. O SDK é
opcional para esse ensaio. A implementação e a suíte da CI usam a biblioteca
padrão Python. Remuneração externa e credenciais não foram necessárias.

A próxima tarefa é expor ao operador autenticado um catálogo local verificado
e somente leitura. A execução de ferramentas, manifests com efeitos, troca de
catálogo em tempo real e transporte remoto seguem critérios próprios.

[Reprodução e resultados](evidence/mcp-discovery.json) ·
[Spec de ciclo de vida](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) ·
[Transporte stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) ·
[Ferramentas](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) ·
[Paginação](https://modelcontextprotocol.io/specification/2025-11-25/server/utilities/pagination) ·
[SDK oficial](https://github.com/modelcontextprotocol/python-sdk)
