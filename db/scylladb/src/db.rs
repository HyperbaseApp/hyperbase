use scylla::{
    prepared_statement::PreparedStatement,
    serialize::row::SerializeRow,
    transport::{errors::QueryError, iterator::RowIterator},
    Bytes, CachingSession, QueryResult, Session, SessionBuilder,
};

use crate::{
    query::{
        admin, admin_password_reset, bucket, bucket_rule, collection, collection_rule, file,
        keyspace, log, project, registration, token,
    },
    statement_cache::StatementCache,
};

pub struct ScyllaDb {
    // Only used to run the fixed set of statements in `init`
    cached_session: CachingSession,
    statement_cache: StatementCache<PreparedStatement>,
}

impl ScyllaDb {
    pub async fn new(
        user: &str,
        password: &str,
        host: &str,
        port: &str,
        replication_factor: &i64,
        cache_size: &usize,
        table_registration_ttl: &u32,
        table_reset_password_ttl: &u32,
        table_log_ttl: &u32,
    ) -> Self {
        hb_log::info(Some("⚡"), "[ScyllaDB] Initializing component");

        let hostname = format!("{host}:{port}");
        let cached_session: CachingSession = CachingSession::from(
            SessionBuilder::new()
                .known_node(&hostname)
                .user(user, password)
                .build()
                .await
                .unwrap(),
            *cache_size,
        );

        Self::init(
            &cached_session,
            replication_factor,
            table_registration_ttl,
            table_reset_password_ttl,
            table_log_ttl,
        )
        .await;

        Self {
            cached_session,
            statement_cache: StatementCache::new(*cache_size),
        }
    }

    fn session(&self) -> &Session {
        self.cached_session.get_session()
    }

    async fn prepare(&self, query: &str) -> Result<PreparedStatement, QueryError> {
        if let Some(statement) = self.statement_cache.get(query) {
            return Ok(statement);
        }
        let statement = self.session().prepare(query).await?;
        self.statement_cache.insert(query, statement.clone());
        Ok(statement)
    }

    /// Must be called after a table is altered or dropped, because prepared
    /// statements keep the column types from when they were prepared.
    pub fn clear_statement_cache(&self) {
        self.statement_cache.clear();
    }

    pub async fn session_query(
        &self,
        query: &str,
        values: impl SerializeRow,
    ) -> Result<QueryResult, QueryError> {
        self.session().query(query, values).await
    }

    pub async fn execute(
        &self,
        query: &str,
        values: impl SerializeRow,
    ) -> Result<QueryResult, QueryError> {
        let statement = self.prepare(query).await?;
        self.session().execute(&statement, values).await
    }

    pub async fn execute_iter(
        &self,
        query: &str,
        values: impl SerializeRow,
    ) -> Result<RowIterator, QueryError> {
        let statement = self.prepare(query).await?;
        self.session().execute_iter(statement, values).await
    }

    pub async fn execute_paged(
        &self,
        query: &str,
        values: impl SerializeRow,
        paging_state: Option<Bytes>,
    ) -> Result<QueryResult, QueryError> {
        let statement = self.prepare(query).await?;
        self.session()
            .execute_paged(&statement, values, paging_state)
            .await
    }

    async fn init(
        cached_session: &CachingSession,
        replication_factor: &i64,
        table_registration_ttl: &u32,
        table_reset_password_ttl: &u32,
        table_log_ttl: &u32,
    ) {
        // Create keyspace
        keyspace::init(cached_session, replication_factor).await;

        // Create tables
        tokio::join!(
            admin::init(cached_session),
            project::init(cached_session),
            collection::init(cached_session),
            bucket::init(cached_session),
            file::init(cached_session),
            token::init(cached_session),
            collection_rule::init(cached_session),
            bucket_rule::init(cached_session),
            registration::init(cached_session, table_registration_ttl),
            admin_password_reset::init(cached_session, table_reset_password_ttl),
            log::init(cached_session, table_log_ttl),
        );
    }
}
