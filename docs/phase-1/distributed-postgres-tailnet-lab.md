# Laboratório PostgreSQL multi-host no GitHub Actions

O laboratório amplia a qualificação multi-container do [PR #164](https://github.com/gasparcsneto/Reddington/pull/164) com dois jobs `ubuntu-24.04` simultâneos e descartáveis. O estado de promoção continua vinculado ao protocolo [H1–H7](distributed-postgres-multihost-experiment-spec.md). A autorização de engenharia e uso do plano gratuito consta no [comentário do proprietário](https://github.com/gasparcsneto/Reddington/pull/164#issuecomment-8288124564).

## Topologia e limites

O job `db` aloja um PostgreSQL 17.7 e um worker Rust. O job `worker` aloja outro worker Rust e uma identidade de coordenação própria. Os jobs comparam fingerprints privados dos IDs de boot, conferem os papéis Tailscale e verificam a rota kernel por `tailscale0`. O PostgreSQL escuta somente no endereço IPv4 da interface Tailscale. Um filtro local limita o tráfego às duas origens esperadas. O overlay autoriza o worker a abrir somente as portas de coordenação do laboratório e de banco no host aprovado.

Cada job gera certificados de teste em diretório efêmero. As CAs públicas seguem apenas pela rede privada autenticada por Tailscale. A chave de cada cliente fica no host que a criou e a chave do servidor permanece no host do banco. O cliente Rust valida nome do servidor, cadeia e identidade do cliente. O banco exige `hostssl` e mapeia cada par certificado/principal ao endereço de origem autorizado. As credenciais e identificadores de rede ficam fora dos relatórios e dos artefatos. A qualificação usa exclusivamente dados sintéticos e nós puros `manual` e `set`.

O banco fica limitado a 1 CPU, 256 MiB, 80 processos, 20 conexões e 128 runs abertos. Usa `fsync`, `synchronous_commit` e `full_page_writes`. Cada processo de teste Rust tem afinidade com uma CPU e teto de 512 MiB de espaço de endereçamento. Cada job expira em 20 minutos. O runner remove o contêiner, volume, certificados de teste e sessão Tailscale no encerramento. Os nós efêmeros também expiram se o runner for perdido. Confira o painel da tailnet após interrupção forçada.

## O que o ensaio executa

| Caso | Invariante verificado pelo driver, em três repetições |
| --- | --- |
| H1 | Dois workers em hosts distintos recebem leases em paralelo com 2, 4 e 8 runs. Cada etapa tem uma conclusão persistida. |
| H2 | O cliente é interrompido depois da admissão durável e antes de entregar o recibo ao chamador. Um novo processo repete a chave e recebe o mesmo run, com uma única admissão registrada. A interrupção é do processo cliente, em um ponto de sincronização explícito. |
| H3 | O processo remoto é terminado após adquirir um lease. Outro worker assume com epoch e tentativa novos. O antigo lease é recusado e a conclusão terminal permanece única. |
| H4 | Uma política de roteamento IPv4 temporária do worker torna inalcançável só o endereço privado do host do banco durante o lease. A rota é verificada antes, durante e depois. O banco segue disponível no host local. Após a restauração, o lease antigo é recusado pelo canal mTLS e o run termina com uma recuperação registrada. |
| H5 | O contêiner de banco é terminado e reaberto com o mesmo volume. O cliente falha durante a indisponibilidade, os recibos e snapshots duráveis sobrevivem e a fila aceita trabalho após o retorno. |
| H6 | Certificado ausente, principal trocado, escrita direta e lease de outro principal são recusados. A revogação do papel remoto impede novo login e preserva o estado. Após restaurar o papel, a escrita direta continua recusada. |
| H7 | A fila rejeita nova admissão quando cheia, permite replay da mesma chave e volta a admitir trabalho ao liberar capacidade. |

O H2 cobre perda após commit e antes do recibo de aplicação, conforme o ponto de corte do driver. O H4 avalia interrupção real da rota do TCP específico do banco. H5 exercita recuperação de uma autoridade usando o mesmo volume. Failover automático entre servidores e replicação pertencem a ensaio posterior conforme o protocolo. A execução não evidencia garantias para efeitos externos.

O driver registra p50 e p95 de cinco amostras de RTT de aplicação no overlay, inclusive HTTP. Para cada carga de H1 registra percentis de admissão e de admissão até a conclusão, vazão incluindo as verificações, CPU e pico de memória do cgroup do banco, CPU e pico de RSS dos processos de fixture em cada host e sessões observadas na barreira. As medições são do build debug. Cada H2–H7 também registra duração da repetição e resultados próprios, incluindo tempos de interrupção e retomada quando aplicáveis. O agendamento reproduzível e testes locais de contrato não qualificam H1–H7 em hosts independentes.

## Ativação inicial pelo proprietário

No Safari do iPhone, use **Solicitar Site para Computador** se os menus de administração estiverem ocultos. A configuração exige acesso ao plano pessoal do Tailscale e às configurações deste repositório.

1. No painel **Billing** do Tailscale, confirme um plano Personal gratuito, uso não comercial e espaço para 40 minutos de nós efêmeros por execução reservada. A oferta publicada tem até 50 recursos com tags e 1.000 minutos de nós efêmeros por mês. Confirme também a disponibilidade gratuita dos runners hospedados padrão para este repositório. Interrompa a ativação se alguma das contas indicar cobrança. [Preços Tailscale](https://tailscale.com/pricing) · [Cobrança GitHub Actions](https://docs.github.com/en/billing/concepts/product-billing/github-actions)
2. Use uma tailnet dedicada ao laboratório, sem dispositivos reais. Em **Access controls**, substitua grants ou ACLs permissivos pelo fragmento abaixo. Mantenha a administração da tailnet restrita ao proprietário e não associe esses papéis a máquinas existentes. [Controle de acesso Tailscale](https://tailscale.com/kb/1018/acls)
3. No GitHub, em **Settings → Environments**, crie `rades-pg-db` e `rades-pg-worker`. Defina a branch permitida `test/rades-postgres-multihost-execution` em ambos. Nessas configurações use **Environment variables** para `RADES_TS_CLIENT_ID` e `RADES_TS_AUDIENCE`, diferentes conforme o papel provisionado no passo 4. [Ambientes GitHub](https://docs.github.com/en/actions/deployment/targeting-different-environments/managing-environments-for-deployment)
4. No Tailscale, abra **Settings → Trust credentials → Credential → OpenID Connect**. Para cada papel crie uma credencial federada escolhendo o emissor GitHub Actions (`https://token.actions.githubusercontent.com`), o subject do ambiente descrito abaixo, o escopo **Auth Keys → Write** e apenas a tag daquele papel. Restrinja a comparação exata de claims aos valores listados abaixo. Transcreva somente o client ID e o audience gerados pelo painel para o ambiente GitHub correspondente. OIDC dispensa OAuth secret e chave de autenticação reutilizável. [Identidade federada Tailscale](https://tailscale.com/kb/1581/workload-identity-federation) · [Tailscale GitHub Action](https://tailscale.com/kb/1276/tailscale-github-action)
5. Após revisar o PR e a CI formal, fixe `<SHA_APROVADO>` nos vínculos OIDC. No repositório, abra **Settings → Secrets and variables → Actions → Variables** e defina `RADES_PG_TAILNET_APPROVED_SHA` como o SHA revisado de 40 caracteres. A branch de desenvolvimento `test/rades-postgres-multihost-tailnet` roda só a CI formal do PR. Quando a configuração estiver pronta, o coordenador publica o mesmo SHA no ref de ativação `test/rades-postgres-multihost-execution`, com a identidade autorizada do proprietário. Para uma nova revisão, confirme o SHA anterior e avance o ref somente por fast-forward. Isso dispara o ensaio sem commit artificial. [Filtros de branches no GitHub Actions](https://docs.github.com/en/actions/writing-workflows/workflow-syntax-for-github-actions#onpushpull_requestpull_request_targetpathspaths-ignore)
6. Em **Actions**, confirme dois jobs paralelos com o SHA aprovado. Ao concluir, retire `RADES_PG_TAILNET_APPROVED_SHA` para fechar a janela. Em **Machines**, verifique a remoção dos dois nós efêmeros. Remova as credenciais federadas e a política de acesso caso o laboratório seja desativado. [Nós efêmeros Tailscale](https://tailscale.com/kb/1111/ephemeral-nodes)

Fragmento mínimo para a tailnet dedicada:

```json
{
  "tagOwners": {
    "tag:rades-pg-db": ["autogroup:admin"],
    "tag:rades-pg-worker": ["autogroup:admin"]
  },
  "grants": [
    {
      "src": ["tag:rades-pg-worker"],
      "dst": ["tag:rades-pg-db"],
      "ip": ["tcp:7443", "tcp:55432"]
    }
  ]
}
```

| Campo | Valor |
| --- | --- |
| Subject de `rades-pg-db` | `repo:gasparcsneto@332136256/Reddington@1495832542:environment:rades-pg-db` |
| Subject de `rades-pg-worker` | `repo:gasparcsneto@332136256/Reddington@1495832542:environment:rades-pg-worker` |
| `repository` | `gasparcsneto/Reddington` |
| `event_name` | `push` |
| `ref` | `refs/heads/test/rades-postgres-multihost-execution` |
| `workflow_ref` | `gasparcsneto/Reddington/.github/workflows/rades-postgres-multihost.yml@refs/heads/test/rades-postgres-multihost-execution` |
| `sha` | SHA de 40 caracteres revisado e aprovado |
| `actor` | `gasparcsneto` |
| `runner_environment` | `github-hosted` |

## Fontes fixadas e recuperação

- PostgreSQL 17.7 usa a imagem por digest já presente em `tests/postgres_container_smoke.py`. O driver recompila a fixture com `Cargo.lock`, usando o mesmo crate e o backend Rust efetivo do PR #164.
- O cliente Linux amd64 `1.104.4` é conferido pelo SHA-256 `624ea093d47d62cf56f17b8332d74b8decda4a1faa610ebc60a1de334b2b3dc9`. O daemon usa estado em memória. O cliente autentica por OIDC com um token de curta duração em arquivo efêmero privado, sem aceitar rotas anunciadas, DNS do overlay ou SSH. A primeira ativação parou antes da conexão porque a Action fixada forçava `--accept-routes` e o cliente recusou a flag duplicada. A integração chama agora o cliente pinado diretamente com uma única opção para cada restrição. [Primeira ativação](https://github.com/gasparcsneto/Reddington/actions/runs/53192623940) · [SHA-256 do binário](https://pkgs.tailscale.com/stable/tailscale_1.104.4_amd64.tgz.sha256)
- Se as identidades, a rota, a montagem privada, o digest ou os limites divergirem, o ensaio falha antes de produzir uma qualificação. Verifique o SHA, a elegibilidade do plano, os claims e cada porta autorizada. Em caso de cancelamento ou prazo excedido, confirme a expiração dos nós e recomece com os dois jobs no mesmo `run_attempt`. Preserve evidências anteriores no registro do RADES.
- Nenhum evento de aprovação do protocolo ou alteração no checkpoint original é produzido por este workflow. Após obter os resultados, a decisão de promoção continua no registro operacional do RADES.

## Evidências e retomada

Na tentativa 2 do run `53203257248`, ambos os runners autenticaram por OIDC com os subjects imutáveis e a limpeza foi concluída. O worker recebeu a identidade do nó de banco antes de o join do banco terminar e recusou a primeira consulta de rota. O banco aguardou a troca de confiança até o prazo. A falha ocorreu antes de H1 e os logs agregam interface, endereço e origem de rota no mesmo erro, sem identificar qual predicado ainda estava ausente.

O driver agora aguarda por até 95 segundos que endereço local, dispositivo de rota e origem de rota IPv4 convirjam. O driver interrompe imediatamente se a identidade do nó ou seu IPv4 não estiver no escopo aprovado e só libera a troca das CAs depois de validar todos os predicados. Se o prazo terminar, o motivo sanitizado discrimina a condição pendente sem expor endereços. [Tentativa 2](https://github.com/gasparcsneto/Reddington/actions/runs/53203257248/attempts/2) · [Subjects imutáveis](https://docs.github.com/en/actions/reference/security/oidc#immutable-subject-claims)

O run `53211758660` no SHA `184ad8b64aa05fc30517f445979f5a942156db2f` confirmou boots distintos, rota privada, mTLS e segregação de privilégios. H1–H6 concluíram três repetições cada. A primeira repetição H7 falhou, e os dois steps de limpeza terminaram com sucesso. Foram concluídas 18 de 21 repetições. [Run operacional](https://github.com/gasparcsneto/Reddington/actions/runs/53211758660) · [Evidência estruturada](evidence/distributed-postgres-tailnet-attempt.json)

A reprodução local com PostgreSQL 17 e mTLS mostrou que o H7 antigo tentava admitir o run excedente após duas etapas. O agendador ainda priorizava os nós iniciais de execuções anteriores, então nenhum run havia chegado ao estado terminal. O PostgreSQL devolveu `Capacity` conforme o contrato.

O ensaio agora libera exatamente uma vaga antes de testar a nova admissão. Ele mantém as verificações de recusa e idempotência quando a fila está cheia, audita o run excedente e confirma a contagem de conclusões e a fila vazia. O mesmo cenário roda na CI regular, no laboratório multi-container. O proprietário confirmou os dois claims OIDC `sha` e a variável `RADES_PG_TAILNET_APPROVED_SHA` no SHA corrigido após a CI formal. [Autorização](https://github.com/gasparcsneto/Reddington/pull/451#issuecomment-8293328095)

### Qualificação operacional concluída

O run `53215176488`, tentativa 1, passou **21 de 21 repetições H1–H7** no SHA operacional `42c1baf0d83ee6ac1faf8011d5dad1db068449c0`. Os logs registraram boots distintos, OIDC efêmero, rota privada, mTLS e segregação de privilégios. Os dois jobs concluíram a remoção dos recursos descartáveis e a desconexão da tailnet. O banco de teste confirmou a remoção de contêineres e volume.

As cinco amostras de RTT de aplicação no overlay tiveram p50 de 9,469 ms e p95 de 11,141 ms. Em H3, o tempo observado até a recuperação ficou entre 5,086 s e 5,308 s. Em H5, da disponibilidade do banco até a retomada, o tempo ficou entre 395 ms e 396 ms. Em cada H7, a fila rejeitou a nova admissão com 128 execuções abertas, reutilizou a chave idempotente, liberou a vaga após 129 etapas e concluiu 129 runs, com fila vazia. São medições do build debug com dados sintéticos.

A conclusão se aplica à tarefa experimental PostgreSQL do RADES. SQLite continua padrão. A promoção em produção segue sujeita aos gates de implantação e o ensaio H5 recuperou um banco com o mesmo volume. O RADES registra **149/150** neste checkpoint. A qualificação independente do Hermes permanece pendente. [Run](https://github.com/gasparcsneto/Reddington/actions/runs/53215176488) · [CI do SHA operacional](https://github.com/gasparcsneto/Reddington/actions/runs/53213252458) · [Evidência por repetição](evidence/distributed-postgres-tailnet-qualification.json)
