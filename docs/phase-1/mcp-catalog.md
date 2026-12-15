# F1-MCP-CATALOG · Catálogo MCP no Studio

O Reddington pode carregar um catálogo MCP 2025-11-25 no início do servidor.
O arquivo é um snapshot produzido pelo CLI de descoberta. A configuração
local fixa o SHA-256 dos bytes aprovados. O servidor verifica o hash e o
formato antes de abrir a porta. Uma configuração parcial, um hash divergente
ou um snapshot inválido impedem a inicialização. O SHA-256 atesta os bytes
contra a configuração fornecida pelo operador. A proveniência do executável
MCP continua sob responsabilidade de quem executa a descoberta.

Com autenticação local ativa, um operador pode ler `GET /api/mcp/catalog`.
A resposta inclui o identificador do peer, o protocolo, o SHA-256 do
snapshot, os nomes e hashes dos esquemas aprovados e o número de declarações
excluídas. O mesmo catálogo aparece em **MCP catalog** no Studio. Contas de
perfil recebem HTTP 403. Uma requisição sem sessão recebe HTTP 401, inclusive
no modo legado de operador local. Um operador autenticado sem catálogo
configurado recebe `null` e o painel fica oculto.

O arquivo fica em memória durante o processo. Trocar o snapshot exige
revisar os bytes, atualizar o pin e reiniciar. A API aceita leitura apenas e
o catálogo fica separado da seleção de ferramentas executáveis. O Studio
exibe metadados e hashes, sem montar peers, enviar prompts ou iniciar
execução no transporte MCP.

## Configuração

Gere o snapshot com o manifesto revisado e as permissões explícitas do CLI.
O exemplo usa a fixture e grava em `.reddington/`, fora do Git. Revise a
saída antes de configurar seu hash. Configure `REDDINGTON_AUTH_FILE` conforme
o guia de identidade local.

```sh
umask 077
mkdir -p .reddington
python3 -m integrations.mcp --manifest tests/fixtures/mcp-catalog.json \
  --allow text.preview --runtime "$PWD/tests/mcp_catalog_peer.py" \
  -- /usr/bin/python3 "$PWD/tests/mcp_catalog_peer.py" \
  > .reddington/mcp-catalog.json
sha256sum .reddington/mcp-catalog.json
```

Defina `REDDINGTON_MCP_CATALOG` com o caminho para esse arquivo e
`REDDINGTON_MCP_CATALOG_SHA256` com o hash revisado em 64 dígitos hexadecimais
minúsculos. Inicie o servidor e entre como operador.

## Validação

```sh
cargo build --locked
python3 tests/mcp_catalog_smoke.py
python3 tests/mcp_catalog_smoke.py --discover --browser
```

A CI verifica o contrato HTTP e a interpretação estrita do snapshot. O
ensaio local gerou o catálogo com o CLI isolado e abriu o Studio no Chromium
em 1440 × 900 e 390 × 844. O teste verifica visibilidade para operador,
ocultação para perfil e sem sessão, rejeição de gravação, alteração dos bytes
durante o processo, rejeição dessa alteração num novo processo e falha de
inicialização quando a autenticação não foi configurada.

[Identidade](identity.md) · [Descoberta MCP](mcp-discovery.md) ·
[Ensaio reproduzível](../../tests/mcp_catalog_smoke.py)
