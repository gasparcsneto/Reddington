# Qualificação operacional Cloud Only

O PR #163 demonstrou delegação nativa em uma unidade efêmera do GitHub Actions. Este incremento acrescenta o laboratório PostgreSQL multi-container com o cliente Rust e o procedimento para a qualificação real do Hermes. Os critérios do checkpoint de 148/150 e o gate H1–H7 continuam vigentes. [Checkpoint](../rades/distributed-postgres-multihost-experiment-spec-state.json) · [Prova de delegação](https://github.com/gasparcsneto/Reddington/actions/runs/51427191978)

## PostgreSQL · etapa intermediária

O laboratório usa PostgreSQL 17.7 Alpine fixado por digest e a feature `postgres-tls` do Reddington. Uma bridge interna liga cinco namespaces de rede, um do banco, dois de clientes coordenadores e dois de brokers de teste com principais de worker distintos. Nenhuma porta é publicada. O bootstrap do administrador usa o socket Unix dentro do container do banco; o HBA TCP só admite os papéis autenticados por certificado. Chaves e material da CA são descartáveis. Apenas o container do banco recebe a chave do servidor e cada broker recebe apenas sua identidade worker e a identidade de coordenação necessária ao contrato atual do broker. Workers de produção continuam fora do escopo.

```sh
python3 -B tests/postgres_container_smoke.py
# Se a imagem fixada e as dependências Rust já estiverem no cache do executor.
python3 -B tests/postgres_container_smoke.py --offline
```

O teste disputa admissões com a mesma chave a partir de clientes diferentes. Dois brokers concorrem pela etapa inicial. O broker que perde a disputa tem sua tentativa de usar o lease do outro recusada. O processo vencedor é interrompido com o lease em vigor; após a expiração, o outro broker assume com epoch maior e o histórico registra uma conclusão do run. O teste também recusa identidade mTLS incorreta ou ausente e escrita direta com o papel de worker.

A bridge desconecta um cliente com conexão aberta e restaura a rota. A sessão anterior falha no prazo de I/O, e uma sessão TLS nova recupera o mesmo recibo sem adicionar eventos. Depois de parar o servidor de forma abrupta, PostgreSQL reabre o mesmo volume descartável e o cliente lê recibos e eventos preservados. A fixture remove containers, volumes anônimos e a rede. Tempo de recuperação observado neste laboratório não estabelece SLO multi-host.

### Fronteira de promoção

- O laboratório valida concorrência, autenticação, falha de processo, falha de rota virtual e recuperação do mesmo banco em um host. O kernel, o armazenamento subjacente e a interrupção do host continuam comuns.
- Dois jobs padrão Linux do GitHub Actions podem fornecer VMs distintas. Para H1–H7, cada VM precisa alcançar o endpoint PostgreSQL por uma rota privada autorizada. O GitHub Actions não fornece uma rede privada comum por padrão. WireGuard precisa de um endpoint UDP alcançável e já autorizado. OIDC pode identificar jobs para um gateway existente que suporte TCP, preservando TLS de ponta a ponta. Um portal de preview do Codex Cloud e artefatos do Actions não fornecem esse transporte.
- Uma alternativa, se já houver um gateway autorizado, é usar duas VMs hospedadas, gerar chaves distintas localmente, trocar somente CSRs e certificados públicos por um canal autenticado e restringir rotas e papéis ao ensaio. O gateway precisa isolar as identidades do job, expirar as rotas ao final e permitir interrupção controlada de uma única rota. A execução depende de disponibilidade e aprovação da topologia. PostgreSQL não deve ganhar listener público.
- VMs aninhadas ou namespaces locais permitem ensaios complementares com kernels ou redes separados e um evento de falha compartilhado no runner externo. A matriz H1–H7 em hosts independentes e a promoção de produção conservam os gates originais. SQLite continua padrão.

[Experimento multi-host](distributed-postgres-multihost-experiment-spec.md) · [Documentação de rede do GitHub](https://docs.github.com/en/actions/concepts/runners/private-networking) · [WireGuard](https://docs.github.com/en/actions/how-tos/manage-runners/github-hosted-runners/connect-to-a-private-network/connect-with-wireguard)

## Hermes · qualificação real

A revisão estática do candidato registra os digests, inventário, proveniência e as condições que impedem sua entrega. [Revisão do bundle](hermes-bundle-review.md)

O bundle precisa estar disponível no runner e acompanhado do manifesto completo e do SHA-256 aprovado por canal independente. O caminho absoluto deve ser o mesmo registrado em `venv/pyvenv.cfg`. Usar os checks atuais para inventário, propriedade, permissões, layout, dependências, binários e pesos pinados. Publicar apenas atestação sanitizada, sem conversas, credenciais ou cópia automática do bundle.

Em um checkout do SHA revisado, num job Linux hospedado descartável que já recebeu os artefatos pelos meios autorizados, executar:

```sh
bash scripts/rades/qualify-hosted-hermes.sh "$bundle" "$manifest" "$approved_manifest_sha256"
```

A unidade executa como o usuário nomeado do job, delega CPU, memória e PIDs e aplica os checks existentes antes de lançar o processo. O bundle e o manifesto são montados em leitura. O scratch tmpfs privado tem 64 MiB e fica separado do diretório do journal. É necessário que Bubblewrap e os namespaces usados pelo operador funcionem sem alterar a política do host. A unidade tem prazo fixo e teardown no fim.

O procedimento novo invoca o CLI real durante quatro operações. Verifica um turno com recibo e uso do modelo, cancela depois de receber texto com o cgroup populado, interrompe o operador durante outro turno e volta pelo mesmo diretório de estado. Para retomar, exige que a reserva anterior tenha sido limpa antes da prontidão da nova. A coleta verifica os limites efetivos de 1 CPU, 2 GiB RAM, zero swap e 64 PIDs, e exige retirada do cgroup, scratch e journal antes da atestação. A recuperação testada ocorre dentro da mesma VM. A perda do job inteiro tem outra fronteira de persistência.

Sem o pacote autorizado e seu digest, a CI verifica a sintaxe e a presença do runtime. A prova sintética de cgroup do PR #163 continua evidência separada. Se a delegação deixar de funcionar, a opção OCI exige revisão de equivalência e autorização antes de substituir o requisito.

[Contrato do operador](hermes-acp-local-operator.md) · [Modelo de manifesto](../../integrations/acp_manifest.py) · [Parecer Cloud Only](cloud-only-execution.md)
