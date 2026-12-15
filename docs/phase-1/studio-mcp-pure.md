# F1-STUDIO-MCP-PURE · Revisão da fixture no Studio

O painel **MCP fixture preview** fica disponível para operadores autenticados
quando o servidor está configurado com `REDDINGTON_MCP_PREVIEW_ROOT`. O
Studio lê de `GET /api/mcp/pure` o nome da fixture, o SHA-256 do esquema e os
limites dos argumentos. O catálogo MCP continua acessível em seu painel de
somente leitura.

1. Preencha o texto e o limite de caracteres e use **Review arguments**. O
   Studio exibe os valores exatos que serão aprovados. Editar um campo
   invalida essa revisão.
2. Use **Approve fixture call** para gerar o recibo de uso único. O Studio
   exibe o ID, o hash dos argumentos e a expiração e bloqueia a edição dos
   valores revisados. Aprovar não dispara uma chamada.
3. Use **Run approved fixture** para enviar a revisão aprovada. O Studio
   apresenta a saída estruturada e o estado **Confirmed** ou **Failed**.
   **Refresh receipt** consulta o estado no servidor. **New review** prepara
   outra revisão com os campos editáveis.

O envio usa a revisão capturada, inclusive se um campo visual for alterado
depois. O Studio bloqueia o controle após a tentativa. Se a requisição
falhar antes de consumir o recibo, **Refresh receipt** pode confirmar que
ele continua disponível e liberar um novo disparo explícito. Um recibo
consumido ou expirado fica indisponível. A API valida o operador, o login, os
argumentos e a expiração no servidor. A consulta recupera o estado
persistido. O resultado recebido fica na sessão do Studio.

## Verificação

```sh
cargo build --locked
python3 tests/mcp_approval_smoke.py
python3 tests/studio_mcp_preview_smoke.py
python3 tests/studio_mcp_preview_smoke.py --sandbox
```

O ensaio de Chromium em desktop e viewport de 390 × 844 confirma que revisar
não envia requisição de aprovação, que editar invalida a revisão e que
aprovar não invoca a fixture. A execução transmite os valores revisados uma
vez, exibe o resultado e permite consultar o recibo. A visita com uma conta
de perfil mantém o painel indisponível. O teste adianta o relógio do navegador
para verificar a desativação por expiração. O adaptador controlado também
reproduz a falha e confirma que o Studio mostra o consumo do recibo. A rodada
com Bubblewrap executa o mesmo fluxo com a fixture pura local e recupera um
recibo após uma interrupção de transporte anterior ao consumo.

A próxima etapa é especificar o vínculo entre aprovação MCP e uma revisão
de workflow durável antes de habilitar chamadas por nós.

[Contrato de aprovação](mcp-pure-approval.md) ·
[Smoke no Studio](../../tests/studio_mcp_preview_smoke.py)
