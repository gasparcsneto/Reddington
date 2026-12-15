# F1-IDENTITY · Acesso ao Studio local

O modo autenticado é habilitado por `REDDINGTON_AUTH_FILE`, apontando para um
JSON local com permissões privadas, como `0600`. Sem o arquivo configurado, o
servidor mantém o modo de operador confiável em loopback. O processo continua
aceitando somente loopback em ambos os modos. O arquivo configurado contém
identidades e verificadores, com pelo menos um operador e no máximo 32 contas.

```json
[
  {"id":"owner","role":"operator","token_sha256":"<sha256-do-token-do-operador>"},
  {"id":"agent-a","role":"profile","profile":"alpha","token_sha256":"<sha256-do-token-do-perfil>"}
]
```

Gere um token aleatório distinto de 64 dígitos hexadecimais para cada
identidade. Guarde o token em um gerenciador local e grave somente o SHA-256
do texto no arquivo de configuração. A entrada interativa abaixo permite
calcular o verificador evitando argumentos com credenciais no histórico.

```sh
python3 -c 'import getpass, hashlib; print(hashlib.sha256(getpass.getpass().encode()).hexdigest())'
```

O Studio apresenta login quando a configuração está ativa. O token de
entrada é trocado por uma sessão aleatória de 30 minutos. Um novo login
revoga a sessão anterior da mesma identidade. Reiniciar ou trocar o arquivo
e reiniciar revoga todas as sessões. O navegador mantém a sessão apenas
em memória e a envia em `Authorization: Bearer`. Recarregar o Studio exige
novo login. Sair revoga a sessão no servidor e fecha o stream de eventos
que estiver em andamento.

| Identidade | Escopo |
|---|---|
| `operator` | Workflows da instância, execuções, eventos, inferência local, perfis, aprovações e auditoria |
| `profile` | Memória e turnos do perfil configurado e descoberta de capacidades puras |
| Sessão ausente, substituída, revogada ou expirada | Login e status do modo de acesso. Endpoints de dados retornam HTTP 401. |
| Sessão autenticada fora do escopo | Requisição recusada com HTTP 403 antes dos handlers de dados. |

O escopo é calculado pelo servidor para o caminho decodificado. A interface
também restringe os controles da conta de perfil. As operações de reserva,
aprovação e cancelamento registram o ID autenticado na auditoria. Eventos
históricos continuam com o identificador de operador local que os criou.
Manter tokens, configuração e banco fora do controle de versão. Esta
entrega cobre acesso local e funções fixas. TLS, provedor externo de
identidade e autorização por proprietário de workflow ficam em fases
posteriores. Uma inferência já admitida permanece sujeita ao prazo
operacional existente e ao cancelamento pelo navegador.

## Validação

```sh
cargo build --locked
python3 tests/identity_smoke.py
python3 tests/identity_smoke.py --browser
```

O teste usa credenciais aleatórias efêmeras, dois perfis, um operador, um
worker e um receptor de teste. Verifica acesso entre perfis, inclusive com
segmento codificado, recusa das rotas de resultados, SSE e auditoria ao
perfil, substituição de sessão, logout durante SSE e atribuição das
decisões no banco. No Chromium com viewport de 390 × 844, verifica login,
painel de perfil, logout e conclusão de uma execução pelo SSE autenticado.
A CI executa o smoke HTTP sem depender do Chromium.

[Implementação](../../src/identity.rs) · [Smoke de identidade](../../tests/identity_smoke.py) ·
[Dependências adicionais](../../audit/licensing/identity-dependencies.csv)
